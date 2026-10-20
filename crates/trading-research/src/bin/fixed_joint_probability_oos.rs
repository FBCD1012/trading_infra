use anyhow::{Context, ensure};
use clap::Parser;
use std::{
    io::{self, IsTerminal, Write},
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::Duration,
};
use trading_infra::{
    observability::{
        HealthState, ModuleDescriptor, ModuleKind, ObservabilityLayer,
        compute::{ComputeObserver, ComputeOperation, ComputeOutput},
        current_process_identity, init_process_observability_with_settings,
    },
    path_structure_sources::PathStructureLiquidityClient,
    process_lock::RecoverablePidLock,
    storage::atomic_json,
};
use trading_research::continuous_depth_collection::ContinuousCollection;
use trading_research::dynamic_joint_live::{model::FrozenEnhancement, recorder::LiveDynamic};
use trading_research::fixed_joint_oos::{
    FrozenJoint, JointOos, PROTOCOL, collection_generation_key,
};
use trading_research::fixed_joint_oos_display::{
    countdown_line, evaluation_card, live_line, pending_prediction, prediction_card,
    settlement_line, status_notice,
};
use trading_research::fixed_joint_oos_panel::{
    MarketPulse, PanelRenderer, PanelSnapshot, panel_lines,
};
use trading_research::joint_microstructure_rebuild::{
    frozen_v3::FrozenCandidate,
    live_wall::{LiveWall, WallPoller},
    live_wall_display::{compact_prediction_card, paired_evaluation_card, paired_settlement_card},
};
use trading_research::live_range_depth::ReceivedRangeDepth;

#[derive(Debug, PartialEq, Eq, Clone, Copy)]
enum DisplayMode {
    Panel,
    CompactLog,
    Verbose,
}
fn display_mode(interactive: bool, verbose: bool, once: bool) -> DisplayMode {
    if verbose {
        DisplayMode::Verbose
    } else if interactive && !once {
        DisplayMode::Panel
    } else {
        DisplayMode::CompactLog
    }
}

struct CompactOutput<W: Write> {
    writer: W,
    renderer: PanelRenderer,
}
impl<W: Write> CompactOutput<W> {
    fn new(writer: W) -> Self {
        Self {
            writer,
            renderer: PanelRenderer::default(),
        }
    }
    fn draw(&mut self, rows: &[String], mode: DisplayMode) -> io::Result<()> {
        if mode == DisplayMode::Panel {
            self.writer
                .write_all(self.renderer.render(rows).as_bytes())?;
        } else {
            writeln!(self.writer, "{}", rows.join("\n"))?;
        }
        self.writer.flush()
    }
    fn finish(&mut self) -> io::Result<()> {
        self.writer.write_all(self.renderer.finish().as_bytes())?;
        self.writer.flush()
    }
}
impl<W: Write> Drop for CompactOutput<W> {
    fn drop(&mut self) {
        let _ = self.finish();
    }
}

#[derive(Parser)]
#[command(about = "Prospective frozen RAW Path interaction joint OOS; research only, no trade")]
struct Args {
    /// Persist exact certified phase books + original context + settlement; no enhancement or trading.
    #[arg(long)]
    collect_continuous_depth: bool,
    /// Print the immutable collection generation key and exit without touching output or sources.
    #[arg(long, requires = "collect_continuous_depth")]
    print_collection_generation_key: bool,
    #[arg(long, default_value_t = 16106127360u64)]
    collection_minimum_free_bytes: u64,
    #[arg(long)]
    wall_candidate: Option<PathBuf>,
    #[arg(long, default_value = "http://127.0.0.1:8787/v2/liquidity/snapshot")]
    wall_url: String,
    #[arg(long)]
    artifact: PathBuf,
    #[arg(long)]
    output_dir: PathBuf,
    #[arg(long, default_value = "http://127.0.0.1:8787/v1/liquidity/snapshot")]
    liquidity_url: String,
    #[arg(long, default_value_t = 250)]
    interval_ms: u64,
    #[arg(long)]
    validate_only: bool,
    #[arg(long)]
    once: bool,
    /// Show saved wall/trade evidence below the compact prediction card.
    #[arg(long)]
    verbose: bool,
}

/// Read-only preflight; repeat under the writer lock before creating metadata.
fn validate_output_mode(
    output_dir: &Path,
    expected: &serde_json::Value,
    requires_mode: bool,
) -> anyhow::Result<()> {
    ensure!(
        !output_dir.try_exists()? || output_dir.is_dir(),
        "OOS_OUTPUT_NOT_DIRECTORY: {}",
        output_dir.display()
    );
    let mode_path = output_dir.join("cli_mode.json");
    if mode_path.try_exists()? {
        let saved = atomic_json::read::<serde_json::Value>(&mode_path)
            .with_context(|| format!("OOS_MODE_METADATA_INVALID: {}", mode_path.display()))?;
        ensure!(
            saved == *expected,
            "OOS_MODE_CHANGED_USE_NEW_DIRECTORY: {} | saved={} | requested={} | 旧数据保留；请用 --output-dir 指定当前协议的新目录",
            mode_path.display(),
            saved,
            expected
        );
    } else if requires_mode {
        ensure!(
            !output_dir.join("predictions.csv").try_exists()?,
            "NEW_CANDIDATE_REQUIRES_NEW_DIRECTORY: {} 缺少 cli_mode.json；旧数据保留，请用 --output-dir 指定新目录",
            output_dir.display()
        );
    }
    Ok(())
}

fn main() -> anyhow::Result<()> {
    let args = Args::parse();
    ensure!(
        !args.collect_continuous_depth || (!args.verbose && args.wall_candidate.is_none()),
        "COLLECTION_CANNOT_MIX_CANDIDATE_OR_VERBOSE"
    );
    ensure!(
        args.interval_ms > 0 && args.interval_ms <= 500,
        "interval-ms must be 1..500"
    );
    if args.print_collection_generation_key {
        let base = FrozenJoint::load(&args.artifact)?;
        ensure!(
            base.models.len() == 1,
            "COLLECTION_REQUIRES_MATCHED_SINGLE_BASE"
        );
        writeln!(
            io::stdout(),
            "{}",
            collection_generation_key(&args.artifact)?
        )?;
        return Ok(());
    }
    let interactive = io::stdout().is_terminal();
    let mode = display_mode(interactive, args.verbose, args.once);
    let obs =
        init_process_observability_with_settings("fixed-joint-probability-oos", |settings| {
            // The compact renderer owns terminal rows. Keep all Trace persistence,
            // but do not let the asynchronous log mirror move its cursor.
            if mode != DisplayMode::Verbose {
                settings.terminal_enabled = false;
            }
        })?;
    let module = obs.module(ModuleDescriptor::new(
        "fixed-joint-oos",
        ObservabilityLayer::Research,
        PROTOCOL,
        ModuleKind::ResearchTask,
    ));
    let identity = current_process_identity().expect("observability initialized");
    let base = FrozenJoint::load(&args.artifact)?;
    ensure!(
        !args.collect_continuous_depth || base.models.len() == 1,
        "COLLECTION_REQUIRES_MATCHED_SINGLE_BASE"
    );
    let is_dynamic =
        !args.collect_continuous_depth && base.schema_version == "matched_direction_path_joint.v1";
    let mut dynamic_label = if args.collect_continuous_depth {
        "连续半径训练数据采集（不启用增强）"
    } else {
        "原联合"
    };
    let mut dynamic_depth = false;
    if is_dynamic {
        let frozen = FrozenEnhancement::load(&args.artifact)?;
        dynamic_label = frozen.label();
        dynamic_depth = frozen.requires_depth();
        ensure!(
            chrono::Utc::now().timestamp_millis() > frozen.frozen_at_ms(),
            "DYNAMIC_FREEZE_NOT_PRIOR"
        );
        ensure!(
            args.wall_candidate.is_none(),
            "DYNAMIC_BUNDLE_CANNOT_MIX_LEGACY_CANDIDATE"
        );
    }
    let candidate = args
        .wall_candidate
        .as_ref()
        .map(|path| FrozenCandidate::load(path))
        .transpose()?;
    if let Some(candidate) = &candidate {
        candidate.validate_base_cutoff(base.cutoff())?;
        ensure!(
            candidate.original_sha() == trading_research::raw_joint_model::sha(&args.artifact)?,
            "ORIGINAL_MODEL_IDENTITY"
        );
    }
    let mut mode_identity = serde_json::json!({"wall_candidate_file_sha256":args.wall_candidate.as_ref().map(|p|trading_research::raw_joint_model::sha(p)).transpose()?});
    if args.collect_continuous_depth {
        mode_identity["collection_protocol"] =
            serde_json::json!(trading_research::continuous_depth_collection::LOCAL_CLOCK_PROTOCOL);
    }
    let requires_mode =
        args.wall_candidate.is_some() || is_dynamic || args.collect_continuous_depth;
    validate_output_mode(&args.output_dir, &mode_identity, requires_mode)?;
    if args.validate_only {
        writeln!(
            io::stdout(),
            "[校验通过] {} · RESEARCH ONLY · NO TRADE",
            candidate
                .as_ref()
                .map_or(dynamic_label, FrozenCandidate::label)
        )?;
        return Ok(());
    }
    std::fs::create_dir_all(&args.output_dir)?;
    let _lock = RecoverablePidLock::acquire(
        &args.output_dir.join("runtime.lock"),
        "fixed joint Future OOS",
    )?;
    let mode_path = args.output_dir.join("cli_mode.json");
    validate_output_mode(&args.output_dir, &mode_identity, requires_mode)?;
    if !mode_path.try_exists()? && requires_mode {
        atomic_json::write_pretty_durable_new(&mode_path, &mode_identity)?;
    }
    let stopped = Arc::new(AtomicBool::new(false));
    let mut registrations = Vec::new();
    #[cfg(unix)]
    for signal in [signal_hook::consts::SIGINT, signal_hook::consts::SIGTERM] {
        registrations.push(signal_hook::flag::register(signal, Arc::clone(&stopped))?);
    }
    let open_oos = if args.collect_continuous_depth {
        JointOos::open_collection
    } else {
        JointOos::open
    };
    if args.collect_continuous_depth {
        writeln!(
            io::stdout(),
            "[样本] 加载中｜校验已有样本与过程证据｜不回填旧样本、不训练模型"
        )?;
    }
    let mut oos = open_oos(
        &args.artifact,
        &args.output_dir,
        chrono::Utc::now().timestamp_millis(),
        identity.session_id.clone(),
        identity.run_id.clone(),
    )?;
    oos.set_clock(|| chrono::Utc::now().timestamp_millis());
    let mut collection = if args.collect_continuous_depth {
        let mut c = ContinuousCollection::open_local_clock(
            &args.output_dir.join("continuous_depth"),
            chrono::Utc::now().timestamp_millis(),
            args.collection_minimum_free_bytes,
        )?;
        for p in &oos.predictions {
            c.record_context(p, &oos.artifact)?;
        }
        for s in &oos.settlements {
            c.record_settlement(s)?;
        }
        c.report_with_status(chrono::Utc::now().timestamp_millis(), &oos.status)?;
        Some(c)
    } else {
        None
    };
    oos.release_collected_history();
    let mut paired = args
        .wall_candidate
        .as_ref()
        .map(|path| LiveWall::open(path, &args.output_dir.join("wall_candidate"), &oos))
        .transpose()?;
    let mut dynamic = if is_dynamic {
        Some(LiveDynamic::open(
            &args.artifact,
            &args.output_dir.join("dynamic_candidate"),
            &oos,
        )?)
    } else {
        None
    };
    let wall_poller = if paired.is_some() || dynamic_depth || collection.is_some() {
        Some(WallPoller::start(&args.wall_url)?)
    } else {
        None
    };
    let compute = ComputeObserver::new(identity, "fixed-joint-inference", PROTOCOL);
    let client =
        PathStructureLiquidityClient::new(args.liquidity_url, Duration::from_millis(1500))?;
    writeln!(
        io::stdout(),
        "[启动] {} Future OOS · model={} · 第3分钟预测T0+10分钟 · 等待下一完整T0 · RESEARCH ONLY · NO TRADE",
        paired.as_ref().map_or(
            if is_dynamic || args.collect_continuous_depth {
                dynamic_label
            } else {
                "原路径交互联合"
            },
            LiveWall::model_label
        ),
        &paired
            .as_ref()
            .map(|p| p.model_id())
            .unwrap_or(&oos.model_sha256)[..12]
    )?;
    let mut last_status = String::new();
    let mut last_display_status = String::new();
    let mut last_notice_ms = None;
    if mode == DisplayMode::Verbose && (paired.is_some() || dynamic.is_some()) {
        writeln!(
            io::stdout(),
            "[口径] 按本机已观测成交判断；排空证据合格时允许无新成交｜新口径研究OOS，概率未重新验证"
        )?;
    }
    if dynamic_depth && mode == DisplayMode::Verbose {
        writeln!(
            io::stdout(),
            "[范围深度] 20/100/200bps三阶段认证输入｜缺失沿用配套原联合｜历史/实时同口径尚未验证｜非同墙吸收模型"
        )?;
    }
    let mut emitted_predictions = oos.predictions.len();
    let mut emitted_settlements = oos.settlements.len();
    let mut countdown_open = false;
    let mut last_countdown_second = -1;
    let mut panel = CompactOutput::new(io::stdout());
    let mut pulse = MarketPulse::default();
    let mut last_trade_id = None;
    let mut panel_report = serde_json::Value::Null;
    if mode == DisplayMode::Verbose {
        if let Some(p) = pending_prediction(&oos.predictions, &oos.settlements) {
            writeln!(
                io::stdout(),
                "[恢复] 以下为账本中原有的冻结预测，不是重新计算"
            )?;
            show_prediction(p, paired.as_ref(), dynamic.as_ref(), args.verbose)?;
        }
        show_evaluation(&args.output_dir, &oos, paired.as_ref(), dynamic.as_ref())?;
    } else {
        if collection.is_none() {
            panel_report =
                compact_report(&args.output_dir, &oos, paired.as_ref(), dynamic.as_ref())?;
        }
        if !args.once {
            let now = chrono::Utc::now().timestamp_millis();
            panel.draw(
                &collection.as_ref().map_or_else(
                    || {
                        current_panel(
                            &oos,
                            paired.as_ref(),
                            dynamic.as_ref(),
                            &panel_report,
                            now,
                            pulse.glyph(),
                        )
                        .to_vec()
                    },
                    |c| c.panel(now, &oos.status, pulse.glyph()).to_vec(),
                ),
                mode,
            )?;
            last_countdown_second = now / 1000;
            last_notice_ms = Some(now);
            last_display_status = oos.status.clone();
        }
    }
    module.health(HealthState::Starting, "prospective market history preheat");
    let mut collection_report_at = 0;
    while !stopped.load(Ordering::Relaxed) {
        if let (Some(c), Some(poller)) = (collection.as_mut(), &wall_poller) {
            let (batch, failed, overflow, now) = poller.take_watermarked_batch();
            c.ingest_sourced(batch, failed, overflow, now)?;
        }
        let requested = chrono::Utc::now().timestamp_millis();
        match client.fetch_fresh(requested, 2000) {
            Ok(facts) => {
                let now = chrono::Utc::now().timestamp_millis();
                if let Some(c) = collection.as_mut() {
                    c.observe_committed_trades(
                        &facts.recent_agg_trades,
                        facts.agg_trade_transport.as_ref(),
                        now,
                    )?;
                    c.observe_canonical_facts(&facts, now)?;
                }
                if let Some(id) = facts
                    .recent_agg_trades
                    .iter()
                    .filter_map(|t| t.aggregate_trade_id)
                    .max()
                {
                    last_trade_id = Some(id);
                }
                if let (Some(poller), Some(p)) = (&wall_poller, paired.as_mut()) {
                    poller.drain(p, now);
                    p.capture(&facts, now)?;
                }
                if let (Some(poller), Some(d)) = (&wall_poller, dynamic.as_mut()) {
                    d.history.ingest_polled(
                        || {
                            let (batch, failed, overflow) = poller.take_sourced_batch();
                            (
                                batch
                                    .iter()
                                    .map(|(received, s)| {
                                        ReceivedRangeDepth::from_sourced_snapshot(s, *received)
                                    })
                                    .collect(),
                                failed,
                                overflow,
                            )
                        },
                        || chrono::Utc::now().timestamp_millis(),
                    );
                }
                let operation = compute.begin(
                    ComputeOperation::new("frozen_joint_tick")
                        .with_symbol("BTCUSDT")
                        .with_model_id(oos.model_sha256.clone())
                        .with_protocol_version(PROTOCOL),
                );
                match oos.tick(&facts, now) {
                    Ok(()) => operation.complete(
                        ComputeOutput::new(PROTOCOL).with_quality("status", oos.status.clone()),
                    ),
                    Err(e) => {
                        operation.fail(&e);
                        // Rejected market inputs return Ok with rejection evidence.
                        // Propagated errors include durability failures: never disguise them as a reconnect.
                        return Err(e);
                    }
                }
                if let Some(paired) = paired.as_mut() {
                    for p in &oos.predictions[emitted_predictions..] {
                        paired.record(p, &oos, || chrono::Utc::now().timestamp_millis())?;
                    }
                }
                if let Some(d) = dynamic.as_mut() {
                    for p in &oos.predictions[emitted_predictions..] {
                        d.record(p, || chrono::Utc::now().timestamp_millis())?;
                    }
                }
            }
            Err(e) => {
                tracing::debug!(error_chain=%format!("{e:#}"),"joint source fetch failed");
                let now = chrono::Utc::now().timestamp_millis();
                if let Some(c) = collection.as_mut() {
                    c.observe_committed_trade_gap("LIQUIDITY_SOURCE_FETCH_FAILED", now)?;
                    c.observe_canonical_gap("LIQUIDITY_SOURCE_FETCH_FAILED", now)?;
                }
                oos.disconnected(now)?;
                if args.once {
                    return Err(e);
                }
            }
        }
        if let Some(c) = collection.as_mut() {
            // The trade fetch/tick can cross the final depth cut. Drain again
            // before pairing so a newly frozen prediction is never skipped.
            let (batch, failed, overflow, watermark) = wall_poller
                .as_ref()
                .expect("collection poller")
                .take_watermarked_batch();
            c.ingest_sourced(batch, failed, overflow, watermark)?;
            for p in &oos.predictions[emitted_predictions..] {
                c.record_context(p, &oos.artifact)?;
            }
            for s in &oos.settlements[emitted_settlements..] {
                c.record_settlement(s)?;
            }
            let now = chrono::Utc::now().timestamp_millis();
            if now - collection_report_at >= 10000 {
                c.report_with_status(now, &oos.status)?;
                collection_report_at = now;
            }
        }
        let health_status = collection
            .as_ref()
            .and_then(|c| c.depth_health(chrono::Utc::now().timestamp_millis()).err())
            .map(|e| format!("DEGRADED:DEPTH:{e}"))
            .unwrap_or_else(|| oos.status.clone());
        if health_status != last_status {
            if health_status.starts_with("DEGRADED") {
                module.health(HealthState::Degraded, &health_status);
            } else if health_status == "WARMING_UP" {
                module.health(HealthState::Starting, "preheating");
            } else {
                module.health(HealthState::Healthy, &health_status);
            }
            last_status = health_status;
        }
        if mode == DisplayMode::Verbose && oos.status != last_display_status {
            let now = chrono::Utc::now().timestamp_millis();
            if let Some(line) = status_notice(interactive, &oos.status, last_notice_ms, now) {
                writeln!(io::stdout(), "{line}")?;
                last_notice_ms = Some(now);
                last_display_status = oos.status.clone();
            }
        }
        let evaluation_changed = oos.predictions.len() != emitted_predictions
            || oos.settlements.len() != emitted_settlements;
        if mode == DisplayMode::Verbose {
            for p in &oos.predictions[emitted_predictions..] {
                finish_countdown(&mut countdown_open)?;
                show_prediction(p, paired.as_ref(), dynamic.as_ref(), args.verbose)?;
            }
            for s in &oos.settlements[emitted_settlements..] {
                finish_countdown(&mut countdown_open)?;
                let p = oos.predictions.iter().find(|p| p.event_id == s.event_id);
                if paired.is_some() || dynamic.is_some() {
                    let predictions = paired
                        .as_ref()
                        .map(|s| &s.predictions)
                        .or_else(|| dynamic.as_ref().map(|d| &d.predictions))
                        .unwrap();
                    let row = predictions.iter().find(|r| r["event_id"] == s.event_id);
                    writeln!(io::stdout(), "{}", paired_settlement_card(s, p, row))?;
                } else {
                    writeln!(io::stdout(), "{}", settlement_line(s, p))?;
                }
            }
            if evaluation_changed {
                finish_countdown(&mut countdown_open)?;
                show_evaluation(&args.output_dir, &oos, paired.as_ref(), dynamic.as_ref())?;
            }
        } else if evaluation_changed && collection.is_none() {
            panel_report =
                compact_report(&args.output_dir, &oos, paired.as_ref(), dynamic.as_ref())?;
        }
        emitted_predictions = oos.predictions.len();
        emitted_settlements = oos.settlements.len();
        let now = chrono::Utc::now().timestamp_millis();
        if mode != DisplayMode::Verbose
            && (evaluation_changed
                || args.once
                || (mode == DisplayMode::Panel && now / 1000 != last_countdown_second)
                || (mode == DisplayMode::CompactLog
                    && oos.status != last_display_status
                    && last_notice_ms.is_none_or(|t| now.saturating_sub(t) >= 30000)))
        {
            pulse.observe(last_trade_id);
            panel.draw(
                &collection.as_ref().map_or_else(
                    || {
                        current_panel(
                            &oos,
                            paired.as_ref(),
                            dynamic.as_ref(),
                            &panel_report,
                            now,
                            pulse.glyph(),
                        )
                        .to_vec()
                    },
                    |c| c.panel(now, &oos.status, pulse.glyph()).to_vec(),
                ),
                mode,
            )?;
            last_countdown_second = now / 1000;
            last_display_status = oos.status.clone();
            last_notice_ms = Some(now);
        }
        if mode == DisplayMode::Verbose
            && interactive
            && !args.once
            && now / 1000 != last_countdown_second
        {
            if let Some(p) = pending_prediction(&oos.predictions, &oos.settlements) {
                write!(
                    io::stdout(),
                    "{}",
                    live_line(&countdown_line(p, now, &oos.status))
                )?;
                io::stdout().flush()?;
                countdown_open = true;
            } else {
                write!(
                    io::stdout(),
                    "{}",
                    live_line(&trading_research::fixed_joint_oos_display::waiting_line(
                        &oos.progress_snapshot(now),
                        now
                    ))
                )?;
                io::stdout().flush()?;
                countdown_open = true;
            }
            last_countdown_second = now / 1000;
        }
        if args.once {
            break;
        }
        if collection.is_some() {
            oos.release_collected_history();
            emitted_predictions = oos.predictions.len();
            emitted_settlements = 0;
        }
        thread::sleep(Duration::from_millis(args.interval_ms));
    }
    if let Some(c) = collection.as_mut() {
        c.finish_process()?;
    }
    oos.status = "STOPPED".into();
    if mode == DisplayMode::Panel {
        panel.draw(
            &collection.as_ref().map_or_else(
                || {
                    current_panel(
                        &oos,
                        paired.as_ref(),
                        dynamic.as_ref(),
                        &panel_report,
                        chrono::Utc::now().timestamp_millis(),
                        pulse.glyph(),
                    )
                    .to_vec()
                },
                |c| {
                    c.panel(
                        chrono::Utc::now().timestamp_millis(),
                        &oos.status,
                        pulse.glyph(),
                    )
                    .to_vec()
                },
            ),
            mode,
        )?;
    }
    panel.finish()?;
    finish_countdown(&mut countdown_open)?;
    oos.report(chrono::Utc::now().timestamp_millis())?;
    if let Some(c) = &collection {
        c.report_with_status(chrono::Utc::now().timestamp_millis(), &oos.status)?;
    }
    if let Some(p) = &paired {
        p.report(&oos)?;
    }
    if let Some(d) = &dynamic {
        d.report(&oos)?;
    }
    #[cfg(unix)]
    for id in registrations {
        signal_hook::low_level::unregister(id);
    }
    Ok(())
}

fn compact_report(
    dir: &Path,
    oos: &JointOos,
    paired: Option<&LiveWall>,
    dynamic: Option<&LiveDynamic>,
) -> io::Result<serde_json::Value> {
    if let Some(d) = dynamic {
        return d.report(oos).map_err(io::Error::other);
    }
    if let Some(p) = paired {
        return p.report(oos).map_err(io::Error::other);
    }
    let report = atomic_json::read::<serde_json::Value>(&dir.join("report.json")).and_then(|r| {
        evaluation_card(&r, &oos.model_sha256)?;
        Ok(r)
    });
    match report {
        Ok(r) => Ok(r),
        Err(e) => {
            tracing::warn!(event_code="joint.evaluation_display_unavailable",error_chain=%format!("{e:#}"),"compact evaluation unavailable");
            Ok(serde_json::Value::Null)
        }
    }
}
fn current_panel(
    oos: &JointOos,
    paired: Option<&LiveWall>,
    dynamic: Option<&LiveDynamic>,
    report: &serde_json::Value,
    now: i64,
    pulse: &str,
) -> [String; 5] {
    panel_lines(&PanelSnapshot {
        predictions: &oos.predictions,
        settlements: &oos.settlements,
        candidates: paired
            .map(|p| p.predictions.as_slice())
            .or_else(|| dynamic.map(|p| p.predictions.as_slice())),
        report,
        progress: &oos.progress_snapshot(now),
        status: &oos.status,
        now,
        pulse,
    })
}

fn show_prediction(
    p: &trading_research::fixed_joint_oos::Prediction,
    paired: Option<&LiveWall>,
    dynamic: Option<&LiveDynamic>,
    verbose: bool,
) -> io::Result<()> {
    if let Some(predictions) = paired
        .map(|p| &p.predictions)
        .or_else(|| dynamic.map(|d| &d.predictions))
    {
        let row = predictions.iter().find(|r| r["event_id"] == p.event_id);
        writeln!(io::stdout(), "{}", compact_prediction_card(p, row, verbose))
    } else {
        writeln!(io::stdout(), "{}", prediction_card(p))
    }
}
fn show_evaluation(
    dir: &Path,
    oos: &JointOos,
    paired: Option<&LiveWall>,
    dynamic: Option<&LiveDynamic>,
) -> io::Result<()> {
    if let Some(d) = dynamic {
        let r = d.report(oos).map_err(io::Error::other)?;
        return writeln!(io::stdout(), "{}", paired_evaluation_card(&r));
    }
    if let Some(sidecar) = paired {
        let r = sidecar.report(oos).map_err(io::Error::other)?;
        writeln!(io::stdout(), "{}", paired_evaluation_card(&r))
    } else {
        print_evaluation(dir, &oos.model_sha256)
    }
}

fn print_evaluation(output_dir: &Path, model_sha256: &str) -> io::Result<()> {
    let card = atomic_json::read::<serde_json::Value>(&output_dir.join("report.json"))
        .and_then(|report| evaluation_card(&report, model_sha256));
    match card {
        Ok(card) => writeln!(io::stdout(), "{card}"),
        Err(error) => {
            // Display errors must not interrupt inference or fabricate metrics.
            tracing::warn!(event_code = "joint.evaluation_display_unavailable",
                error_chain = %format!("{error:#}"), "joint evaluation report unavailable");
            writeln!(
                io::stdout(),
                "[OOS评估] 指标不可用｜报告读取或校验失败，详见后台Trace"
            )
        }
    }
}

fn finish_countdown(open: &mut bool) -> io::Result<()> {
    if *open {
        writeln!(io::stdout())?;
        *open = false;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_tty_is_a_panel_and_pipes_have_no_cursor_control() {
        assert_eq!(display_mode(true, false, false), DisplayMode::Panel);
        assert_eq!(display_mode(false, false, false), DisplayMode::CompactLog);
        assert_eq!(display_mode(true, false, true), DisplayMode::CompactLog);
        assert_eq!(display_mode(true, true, false), DisplayMode::Verbose);
        let rows = ["预测", "原因", "上次", "评估", "状态"].map(str::to_owned);
        let mut log = Vec::new();
        {
            let mut output = CompactOutput::new(&mut log);
            output.draw(&rows, DisplayMode::CompactLog).unwrap();
        }
        assert_eq!(
            String::from_utf8(log).unwrap(),
            "预测\n原因\n上次\n评估\n状态\n"
        );
    }
    #[test]
    fn compact_output_restores_terminal_even_when_scope_exits_on_error() {
        let rows = ["预测", "原因", "上次", "评估", "状态"].map(str::to_owned);
        let mut bytes = Vec::new();
        let fail = |sink: &mut Vec<u8>| -> io::Result<()> {
            let mut output = CompactOutput::new(sink);
            output.draw(&rows, DisplayMode::Panel)?;
            Err(io::Error::other("fixture error"))
        };
        assert!(fail(&mut bytes).is_err());
        let text = String::from_utf8(bytes).unwrap();
        assert!(text.ends_with("\x1b[?7h\n"));
        assert_eq!(text.matches('\n').count(), 5);
    }

    #[test]
    fn compact_is_default_and_verbose_is_opt_in() {
        let base = [
            "joint-oos",
            "--artifact",
            "model.json",
            "--output-dir",
            "oos",
        ];
        let compact = Args::try_parse_from(base).unwrap();
        assert!(!compact.verbose);
        let detailed = Args::try_parse_from(base.into_iter().chain(["--verbose"])).unwrap();
        assert!(detailed.verbose);
        assert_eq!(compact.artifact, detailed.artifact);
        assert_eq!(compact.output_dir, detailed.output_dir);
    }

    #[test]
    fn generation_key_mode_is_explicit_and_collection_only() {
        let args = Args::try_parse_from([
            "joint-oos",
            "--artifact",
            "model.json",
            "--output-dir",
            "unused",
            "--collect-continuous-depth",
            "--print-collection-generation-key",
        ])
        .unwrap();
        assert!(args.print_collection_generation_key);
        assert!(args.collect_continuous_depth);
    }
}
