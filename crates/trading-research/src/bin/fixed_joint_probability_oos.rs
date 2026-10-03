use anyhow::ensure;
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
        current_process_identity, init_process_observability,
    },
    path_structure_sources::PathStructureLiquidityClient,
    process_lock::RecoverablePidLock,
    storage::atomic_json,
};
use trading_research::fixed_joint_oos::{FrozenJoint, JointOos, PROTOCOL};
use trading_research::fixed_joint_oos_display::{
    countdown_line, evaluation_card, pending_prediction, prediction_card, settlement_line,
    status_line,
};
use trading_research::joint_microstructure_rebuild::{
    frozen_wall::FrozenWall,
    live_wall::{LiveWall, WallPoller},
};

#[derive(Parser)]
#[command(about = "Prospective frozen RAW Path interaction joint OOS; research only, no trade")]
struct Args {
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
}
fn main() -> anyhow::Result<()> {
    let args = Args::parse();
    ensure!(
        args.interval_ms > 0 && args.interval_ms <= 500,
        "interval-ms must be 1..500"
    );
    let obs = init_process_observability("fixed-joint-probability-oos")?;
    let module = obs.module(ModuleDescriptor::new(
        "fixed-joint-oos",
        ObservabilityLayer::Research,
        PROTOCOL,
        ModuleKind::ResearchTask,
    ));
    let identity = current_process_identity().expect("observability initialized");
    FrozenJoint::load(&args.artifact)?;
    if let Some(path) = &args.wall_candidate {
        let candidate = FrozenWall::load(path)?;
        ensure!(
            candidate.original_sha() == trading_research::raw_joint_model::sha(&args.artifact)?,
            "ORIGINAL_MODEL_IDENTITY"
        );
    }
    if args.validate_only {
        writeln!(
            io::stdout(),
            "[校验通过] 原联合{} · RESEARCH ONLY · NO TRADE",
            if args.wall_candidate.is_some() {
                "＋活跃墙条件增强"
            } else {
                ""
            }
        )?;
        return Ok(());
    }
    std::fs::create_dir_all(&args.output_dir)?;
    let _lock = RecoverablePidLock::acquire(
        &args.output_dir.join("runtime.lock"),
        "fixed joint Future OOS",
    )?;
    let mode_path = args.output_dir.join("cli_mode.json");
    let mode = serde_json::json!({"wall_candidate_file_sha256":args.wall_candidate.as_ref().map(|p|trading_research::raw_joint_model::sha(p)).transpose()?});
    if mode_path.exists() {
        ensure!(
            atomic_json::read::<serde_json::Value>(&mode_path)? == mode,
            "OOS_MODE_CHANGED_USE_NEW_DIRECTORY"
        );
    } else if args.wall_candidate.is_some() {
        ensure!(
            !args.output_dir.join("predictions.csv").exists(),
            "NEW_CANDIDATE_REQUIRES_NEW_DIRECTORY"
        );
        atomic_json::write_pretty_durable_new(&mode_path, &mode)?;
    }
    let stopped = Arc::new(AtomicBool::new(false));
    let mut registrations = Vec::new();
    #[cfg(unix)]
    for signal in [signal_hook::consts::SIGINT, signal_hook::consts::SIGTERM] {
        registrations.push(signal_hook::flag::register(signal, Arc::clone(&stopped))?);
    }
    let mut oos = JointOos::open(
        &args.artifact,
        &args.output_dir,
        chrono::Utc::now().timestamp_millis(),
        identity.session_id.clone(),
        identity.run_id.clone(),
    )?;
    oos.set_clock(|| chrono::Utc::now().timestamp_millis());
    let mut paired = args
        .wall_candidate
        .as_ref()
        .map(|path| LiveWall::open(path, &args.output_dir.join("wall_candidate"), &oos))
        .transpose()?;
    let wall_poller = if paired.is_some() {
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
        if paired.is_some() {
            "原联合＋活跃墙条件增强"
        } else {
            "原路径交互联合"
        },
        &paired
            .as_ref()
            .map(|p| p.model_id())
            .unwrap_or(&oos.model_sha256)[..12]
    )?;
    let mut last_status = String::new();
    let mut emitted_predictions = oos.predictions.len();
    let mut emitted_settlements = oos.settlements.len();
    let interactive = io::stdout().is_terminal();
    let mut countdown_open = false;
    let mut last_countdown_second = -1;
    if let Some(p) = pending_prediction(&oos.predictions, &oos.settlements) {
        writeln!(
            io::stdout(),
            "[恢复] 以下为账本中原有的冻结预测，不是重新计算"
        )?;
        show_prediction(p, paired.as_ref())?;
    }
    show_evaluation(&args.output_dir, &oos, paired.as_ref())?;
    module.health(HealthState::Starting, "prospective market history preheat");
    while !stopped.load(Ordering::Relaxed) {
        let requested = chrono::Utc::now().timestamp_millis();
        match client.fetch_fresh(requested, 2000) {
            Ok(facts) => {
                let now = chrono::Utc::now().timestamp_millis();
                if let (Some(poller), Some(p)) = (&wall_poller, paired.as_mut()) {
                    poller.drain(p, now);
                    p.capture(&facts, now)?;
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
            }
            Err(e) => {
                tracing::debug!(error_chain=%format!("{e:#}"),"joint source fetch failed");
                oos.disconnected(chrono::Utc::now().timestamp_millis())?;
                if args.once {
                    return Err(e);
                }
            }
        }
        if oos.status != last_status {
            finish_countdown(&mut countdown_open)?;
            if oos.status.starts_with("DEGRADED") {
                module.health(HealthState::Degraded, &oos.status);
            } else if oos.status == "WARMING_UP" {
                module.health(HealthState::Starting, "preheating");
            } else {
                module.health(HealthState::Healthy, &oos.status);
            }
            writeln!(io::stdout(), "{}", status_line(&oos.status))?;
            last_status = oos.status.clone();
        }
        let evaluation_changed = oos.predictions.len() != emitted_predictions
            || oos.settlements.len() != emitted_settlements;
        for p in &oos.predictions[emitted_predictions..] {
            finish_countdown(&mut countdown_open)?;
            show_prediction(p, paired.as_ref())?;
        }
        emitted_predictions = oos.predictions.len();
        for s in &oos.settlements[emitted_settlements..] {
            finish_countdown(&mut countdown_open)?;
            let p = oos.predictions.iter().find(|p| p.event_id == s.event_id);
            if paired.is_some() {
                writeln!(
                    io::stdout(),
                    "[结算] {}｜上涨={:?}｜平价={}｜不可用={:?}",
                    s.event_id,
                    s.settled_up,
                    s.flat,
                    s.unavailable_reason
                )?;
            } else {
                writeln!(io::stdout(), "{}", settlement_line(s, p))?;
            }
        }
        emitted_settlements = oos.settlements.len();
        if evaluation_changed {
            finish_countdown(&mut countdown_open)?;
            show_evaluation(&args.output_dir, &oos, paired.as_ref())?;
        }
        let now = chrono::Utc::now().timestamp_millis();
        if interactive && !args.once && now / 1000 != last_countdown_second {
            if let Some(p) = pending_prediction(&oos.predictions, &oos.settlements) {
                write!(
                    io::stdout(),
                    "\r\x1b[2K{}",
                    countdown_line(p, now, &oos.status)
                )?;
                io::stdout().flush()?;
                countdown_open = true;
            } else {
                finish_countdown(&mut countdown_open)?;
            }
            last_countdown_second = now / 1000;
        }
        if args.once {
            break;
        }
        thread::sleep(Duration::from_millis(args.interval_ms));
    }
    oos.status = "STOPPED".into();
    finish_countdown(&mut countdown_open)?;
    oos.report(chrono::Utc::now().timestamp_millis())?;
    if let Some(p) = &paired {
        p.report(&oos)?;
    }
    #[cfg(unix)]
    for id in registrations {
        signal_hook::low_level::unregister(id);
    }
    Ok(())
}

fn show_prediction(
    p: &trading_research::fixed_joint_oos::Prediction,
    paired: Option<&LiveWall>,
) -> io::Result<()> {
    if let Some(sidecar) = paired {
        if let Some(row) = sidecar
            .predictions
            .iter()
            .find(|r| r["event_id"] == p.event_id)
        {
            writeln!(
                io::stdout(),
                "{}",
                trading_research::joint_microstructure_rebuild::live_wall_display::prediction_panel(
                    row
                )
            )
        } else {
            writeln!(
                io::stdout(),
                "[受限] 候选本窗口未发布，不补预测；原联合已独立留档"
            )
        }
    } else {
        writeln!(io::stdout(), "{}", prediction_card(p))
    }
}
fn show_evaluation(dir: &Path, oos: &JointOos, paired: Option<&LiveWall>) -> io::Result<()> {
    if let Some(sidecar) = paired {
        let r = sidecar.report(oos).map_err(io::Error::other)?;
        let fmt =
            |v: &serde_json::Value| v.as_f64().map(|x| format!("{x:.4}")).unwrap_or("--".into());
        writeln!(
            io::stdout(),
            "[配对OOS] 有效{}｜待结算{}｜墙介入有效{}｜平价{}｜不可用{}｜未配对{}\n最终 Log Loss {}｜AUC {}｜Brier {}｜原联合 Log Loss {}｜修正{} / 误伤{}",
            r["scored"],
            r["pending"],
            r["wall_scored"],
            r["flat"],
            r["unavailable"],
            r["original_without_candidate"],
            fmt(&r["final"]["log_loss"]),
            fmt(&r["final"]["up_auc"]),
            fmt(&r["final"]["up_brier"]),
            fmt(&r["original"]["log_loss"]),
            r["repaired"],
            r["harmed"]
        )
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
