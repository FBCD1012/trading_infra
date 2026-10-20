use std::{
    collections::BTreeMap,
    io::{self, Write},
    path::PathBuf,
    sync::{
        Arc, LazyLock,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::Duration,
};

use anyhow::ensure;
use chrono::{TimeZone, Utc};
use clap::Parser;
use sha2::{Digest, Sha256};
use trading_core::{
    liquidity_service::AggTradeSnapshot,
    path_structure::PathStructureClassV1,
    path_structure_raw_v2::{
        PATH_STRUCTURE_RAW_COLLECTOR_PROTOCOL_V3, PATH_STRUCTURE_RAW_SCHEMA_V2,
        PathStructureRawLabelPolicyV2, PathStructureRawObservationV2,
        PathStructureRawTrajectoryPointV2,
    },
};
use trading_infra::{
    observability::{
        HealthState, ModuleDescriptor, ModuleKind, ObservabilityLayer, init_process_observability,
    },
    path_structure_sources::PathStructureLiquidityClient,
    process_lock::RecoverablePidLock,
};
use trading_research::ten_minute_path_structure_raw_v2::{
    PathStructureRawRecorderConfigV2, PathStructureRawRecorderV2,
};

const WINDOW_MS: i64 = 600_000;
const FREEZE_GRACE_MS: i64 = 1_000;
const LATE_ARRIVAL_GRACE_MS: i64 = 10_000;
const CONFIG_HASH: &str = "path-structure-raw-live-v2-default";
static COLLECTOR_BUILD_SHA: LazyLock<String> = LazyLock::new(collector_build_sha);

fn collector_build_sha() -> String {
    let sources: &[(&str, &[u8])] = &[
        (
            "collector",
            include_bytes!("ten_minute_path_structure_raw_oos.rs"),
        ),
        (
            "recorder",
            include_bytes!("../ten_minute_path_structure_raw_v2/mod.rs"),
        ),
        (
            "protocol",
            include_bytes!("../../../trading-core/src/path_structure_raw_v2.rs"),
        ),
        (
            "source-client",
            include_bytes!("../../../trading-infra/src/path_structure_sources.rs"),
        ),
    ];
    let mut digest = Sha256::new();
    for (name, source) in sources {
        digest.update(name.as_bytes());
        digest.update([0]);
        digest.update(source);
        digest.update([0]);
    }
    format!("{:x}", digest.finalize())
}

#[derive(Debug, Parser)]
#[command(about = "Collect raw T0-to-T0+600 path facts (research only)")]
struct Args {
    #[arg(long, default_value = "http://127.0.0.1:8787/v1/liquidity/snapshot")]
    liquidity_url: String,
    #[arg(long)]
    output_dir: PathBuf,
    #[arg(long, default_value_t = 250)]
    interval_ms: u64,
    #[arg(long, default_value_t = 3_000)]
    maximum_source_age_ms: i64,
    #[arg(long, default_value_t = 5_000)]
    request_timeout_ms: u64,
    #[arg(long)]
    once: bool,
}

fn main() -> anyhow::Result<()> {
    let args = Args::parse();
    let shutdown_requested = Arc::new(AtomicBool::new(false));
    let _shutdown_signals = ShutdownSignals::install(Arc::clone(&shutdown_requested))?;
    let observability = init_process_observability("ten-minute-path-structure-raw-oos")?;
    let research_module = observability.module(ModuleDescriptor::new(
        "path-structure-raw",
        ObservabilityLayer::Research,
        PATH_STRUCTURE_RAW_COLLECTOR_PROTOCOL_V3,
        ModuleKind::ResearchTask,
    ));
    let source_module = observability.module(ModuleDescriptor::new(
        "path-structure-source",
        ObservabilityLayer::Analysis,
        PATH_STRUCTURE_RAW_COLLECTOR_PROTOCOL_V3,
        ModuleKind::Analyzer,
    ));
    source_module.health(HealthState::Healthy, "path liquidity source initialized");
    ensure!(args.interval_ms > 0, "interval-ms must be positive");
    ensure!(
        args.maximum_source_age_ms >= 0,
        "maximum-source-age-ms must be non-negative"
    );
    ensure!(
        args.request_timeout_ms > 0,
        "request-timeout-ms must be positive"
    );
    std::fs::create_dir_all(&args.output_dir)?;
    let _lock = RecoverablePidLock::acquire(
        &args.output_dir.join("path_structure_raw_runtime_v2.lock"),
        "ten-minute raw path structure Future OOS",
    )?;
    let now_ms = Utc::now().timestamp_millis();
    let mut recorder = PathStructureRawRecorderV2::open(PathStructureRawRecorderConfigV2 {
        output_dir: args.output_dir,
        created_at_ms: now_ms,
        config_hash: CONFIG_HASH.into(),
        label_policy: PathStructureRawLabelPolicyV2::default(),
    })?;
    let client = PathStructureLiquidityClient::new(
        args.liquidity_url,
        Duration::from_millis(args.request_timeout_ms),
    )?;
    research_module.health(HealthState::Healthy, "raw path collector initialized");
    let mut trades = BTreeMap::<u64, AggTradeSnapshot>::new();
    let first_complete_window = ((now_ms + WINDOW_MS - 1) / WINDOW_MS) * WINDOW_MS;
    let mut last_status_second = i64::MIN;
    let mut last_error = String::new();
    let mut source_unavailable = false;
    println!(
        "[启动] Path Structure RAW V2 · 协议={} · 构建={} · 真实T0→T0+600 · RESEARCH ONLY · NO TRADE",
        PATH_STRUCTURE_RAW_COLLECTOR_PROTOCOL_V3,
        &COLLECTOR_BUILD_SHA[..12],
    );
    loop {
        if shutdown_requested.load(Ordering::Relaxed) {
            break;
        }
        let now_ms = Utc::now().timestamp_millis();
        let facts = match client.fetch_fresh(now_ms, args.maximum_source_age_ms) {
            Ok(facts) => facts,
            Err(error) => {
                let message = format!("Liquidity不可用 · {error:#}");
                if !source_unavailable {
                    research_module.health(HealthState::Degraded, &message);
                    source_unavailable = true;
                }
                recorder.mark_active_recovery(now_ms, recovery_error_class(&message))?;
                let settlement_start = recorder.state().settlements.len();
                let settled = recorder.settle_due(now_ms - LATE_ARRIVAL_GRACE_MS)?;
                emit_new_settlement_events(&recorder, settlement_start, None, None, None);
                if settled > 0 {
                    println!("\r\x1b[2K[路径结算] 恢复期限已到，缺失窗口已明确标记为不可训练");
                }
                if should_report_error(&last_error, &message) {
                    println!("\r\x1b[2K[等待] {message}");
                    last_error = message;
                }
                if args.once {
                    return Err(error);
                }
                thread::sleep(Duration::from_millis(args.interval_ms));
                continue;
            }
        };
        if source_unavailable {
            research_module.health(HealthState::Recovering, "liquidity source resumed");
            research_module.recovered("liquidity source healthy");
            source_unavailable = false;
            last_error.clear();
        }
        for trade in &facts.recent_agg_trades {
            if let Some(id) = trade.aggregate_trade_id {
                trades.insert(id, trade.clone());
            }
        }
        let cutoff = now_ms - WINDOW_MS - 10_000;
        trades.retain(|_, trade| trade.ts.timestamp_millis() >= cutoff);

        freeze_t0(
            &mut recorder,
            trades.values(),
            &facts.symbol,
            first_complete_window,
            now_ms,
            facts.source_session_id.as_deref(),
            facts.source_run_id.as_deref(),
            facts.source_event_id.as_deref(),
        )?;
        record_due_seconds(
            &mut recorder,
            trades.values(),
            now_ms,
            args.maximum_source_age_ms,
        )?;
        let settlement_start = recorder.state().settlements.len();
        let settled = recorder.settle_due(now_ms - LATE_ARRIVAL_GRACE_MS)?;
        emit_new_settlement_events(
            &recorder,
            settlement_start,
            facts.source_session_id.as_deref(),
            facts.source_run_id.as_deref(),
            facts.source_event_id.as_deref(),
        );
        if settled > 0 {
            let settlement = recorder.state().settlements.last().expect("new settlement");
            println!(
                "\r\x1b[2K[路径结算] 类别={} · 最终方向={} · 最大上冲={} · 最大下探={} · 可训练={}",
                display_path_class(settlement.path_class),
                display_direction(settlement.settled_up, settlement.flat),
                display_bps(settlement.max_upper_excursion_bps),
                display_bps(settlement.max_lower_excursion_bps),
                display_yes_no(settlement.trainable),
            );
        }
        if args.once {
            break;
        }
        let second = now_ms / 1_000;
        if second != last_status_second {
            print!(
                "\r\x1b[2K{}",
                live_status(&recorder, first_complete_window, now_ms)
            );
            io::stdout().flush()?;
            last_status_second = second;
        }
        thread::sleep(Duration::from_millis(args.interval_ms));
    }
    Ok(())
}

struct ShutdownSignals {
    #[cfg(unix)]
    registrations: Vec<signal_hook::SigId>,
}

impl ShutdownSignals {
    fn install(shutdown_requested: Arc<AtomicBool>) -> anyhow::Result<Self> {
        #[cfg(unix)]
        {
            let registrations = [signal_hook::consts::SIGINT, signal_hook::consts::SIGTERM]
                .into_iter()
                .map(|signal| signal_hook::flag::register(signal, Arc::clone(&shutdown_requested)))
                .collect::<Result<Vec<_>, _>>()?;
            Ok(Self { registrations })
        }
        #[cfg(not(unix))]
        {
            let _ = shutdown_requested;
            Ok(Self {})
        }
    }
}

impl Drop for ShutdownSignals {
    fn drop(&mut self) {
        #[cfg(unix)]
        for registration in self.registrations.drain(..) {
            signal_hook::low_level::unregister(registration);
        }
    }
}

fn recovery_error_class(message: &str) -> &'static str {
    let message = message.to_ascii_lowercase();
    if message.contains("418") || message.contains("ip banned") {
        "binance_http_418"
    } else if message.contains("429") || message.contains("cooldown") {
        "binance_rate_limit_cooldown"
    } else if message.contains("timeout") || message.contains("timed out") {
        "source_timeout"
    } else {
        "liquidity_source_unavailable"
    }
}

fn should_report_error(last_error: &str, message: &str) -> bool {
    last_error != message
}

fn display_path_class(value: PathStructureClassV1) -> &'static str {
    match value {
        PathStructureClassV1::OneSidedUp => "单边上行",
        PathStructureClassV1::OneSidedDown => "单边下行",
        PathStructureClassV1::TwoSided => "双向波动",
        PathStructureClassV1::SpikeReclaim => "冲高回收",
        PathStructureClassV1::NoCross => "未穿越",
        PathStructureClassV1::RepeatedCross => "反复穿越",
        PathStructureClassV1::Unavailable => "不可用",
    }
}

fn display_direction(settled_up: Option<bool>, flat: bool) -> &'static str {
    if flat {
        "FLAT"
    } else {
        match settled_up {
            Some(true) => "UP",
            Some(false) => "DOWN",
            None => "不可用",
        }
    }
}

fn display_bps(value: Option<f64>) -> String {
    value.map_or_else(|| "不可用".into(), |bps| format!("{bps:.2}bps"))
}

fn display_yes_no(value: bool) -> &'static str {
    if value { "是" } else { "否" }
}

fn freeze_t0<'a>(
    recorder: &mut PathStructureRawRecorderV2,
    trades: impl Iterator<Item = &'a AggTradeSnapshot>,
    symbol: &str,
    first_complete_window: i64,
    now_ms: i64,
    source_session_id: Option<&str>,
    source_run_id: Option<&str>,
    source_event_id: Option<&str>,
) -> anyhow::Result<()> {
    let window_start_ms = (now_ms / WINDOW_MS) * WINDOW_MS;
    if window_start_ms < first_complete_window
        || !(window_start_ms..=window_start_ms + FREEZE_GRACE_MS).contains(&now_ms)
    {
        return Ok(());
    }
    let strike = trades
        .filter(|trade| trade.ts.timestamp_millis() <= window_start_ms)
        .max_by_key(|trade| trade.ts.timestamp_millis());
    let Some(strike) = strike else { return Ok(()) };
    let source_as_of_ms = strike.ts.timestamp_millis();
    let inserted = recorder.record_observation(
        PathStructureRawObservationV2 {
            schema_version: PATH_STRUCTURE_RAW_SCHEMA_V2.into(),
            event_id: format!("path-raw-v2:{symbol}:{window_start_ms}"),
            symbol: symbol.into(),
            window_start_ms,
            target_settlement_ms: window_start_ms + WINDOW_MS,
            observation_time_ms: window_start_ms,
            strike_price: strike.price,
            source_as_of_ms,
            source_age_ms: window_start_ms - source_as_of_ms,
            source_sequence_continuous: true,
            config_hash: CONFIG_HASH.into(),
            collector_protocol: PATH_STRUCTURE_RAW_COLLECTOR_PROTOCOL_V3.into(),
            collector_build_sha: COLLECTOR_BUILD_SHA.clone(),
            actionable: false,
        },
        now_ms,
    )?;
    if inserted {
        tracing::info!(
            event_code = "research.persist.completed",
            module = "path-structure-raw",
            event_id = %format!("path-raw-v2:{symbol}:{window_start_ms}"),
            window_id = %window_start_ms,
            dataset_id = "path-structure-raw-future-oos-v2",
            protocol_version = PATH_STRUCTURE_RAW_COLLECTOR_PROTOCOL_V3,
            build_sha = %COLLECTOR_BUILD_SHA.as_str(),
            phase = "freeze_t0",
            source_time_ms = source_as_of_ms,
            receive_time_ms = now_ms,
            age_ms = window_start_ms - source_as_of_ms,
            source_session_id = source_session_id.unwrap_or(""),
            source_run_id = source_run_id.unwrap_or(""),
            source_event_id = source_event_id.unwrap_or(""),
            "path T0 observation persisted"
        );
    }
    Ok(())
}

fn emit_new_settlement_events(
    recorder: &PathStructureRawRecorderV2,
    settlement_start: usize,
    source_session_id: Option<&str>,
    source_run_id: Option<&str>,
    source_event_id: Option<&str>,
) {
    for settlement in recorder
        .state()
        .settlements
        .get(settlement_start..)
        .unwrap_or_default()
    {
        tracing::info!(
            event_code = "research.persist.completed",
            module = "path-structure-raw",
            event_id = %settlement.event_id,
            window_id = %settlement.window_start_ms,
            dataset_id = "path-structure-raw-future-oos-v2",
            protocol_version = %settlement.collector_protocol,
            build_sha = %settlement.collector_build_sha,
            phase = "settlement",
            trainable = settlement.trainable,
            rejection_reason = settlement.unavailable_reason.as_deref(),
            source_session_id = source_session_id.unwrap_or(""),
            source_run_id = source_run_id.unwrap_or(""),
            source_event_id = source_event_id.unwrap_or(""),
            "path window settlement persisted"
        );
    }
}

fn record_due_seconds<'a>(
    recorder: &mut PathStructureRawRecorderV2,
    trades: impl Iterator<Item = &'a AggTradeSnapshot> + Clone,
    now_ms: i64,
    maximum_source_age_ms: i64,
) -> anyhow::Result<()> {
    let observations = recorder.active_observations().cloned().collect::<Vec<_>>();
    for observation in observations {
        let eligible_second_ms = ((now_ms - LATE_ARRIVAL_GRACE_MS) / 1_000) * 1_000;
        let final_second_ms = eligible_second_ms.min(observation.target_settlement_ms);
        let first_second_ms = recorder
            .latest_trajectory_second(&observation.event_id)
            .map_or(observation.window_start_ms, |second| second + 1_000);
        if first_second_ms > final_second_ms {
            continue;
        }
        for second_ms in (first_second_ms..=final_second_ms).step_by(1_000) {
            let latest = trades
                .clone()
                .filter(|trade| trade.ts.timestamp_millis() <= second_ms)
                .max_by_key(|trade| trade.ts.timestamp_millis());
            let Some(latest) = latest else {
                continue;
            };
            let interval_start = second_ms - 1_000;
            let selected = trades
                .clone()
                .filter(|trade| {
                    let ts = trade.ts.timestamp_millis();
                    ts > interval_start && ts <= second_ms
                })
                .collect::<Vec<_>>();
            let (buy, sell, maximum) =
                selected
                    .iter()
                    .fold((0.0_f64, 0.0_f64, 0.0_f64), |acc, trade| {
                        let notional = trade.price * trade.quantity;
                        if trade.aggressive_buy {
                            (acc.0 + notional, acc.1, acc.2.max(notional))
                        } else {
                            (acc.0, acc.1 + notional, acc.2.max(notional))
                        }
                    });
            let as_of_ms = latest.ts.timestamp_millis();
            if second_ms - as_of_ms > maximum_source_age_ms {
                break;
            }
            recorder.record_trajectory(PathStructureRawTrajectoryPointV2 {
                schema_version: PATH_STRUCTURE_RAW_SCHEMA_V2.into(),
                event_id: observation.event_id.clone(),
                window_start_ms: observation.window_start_ms,
                target_settlement_ms: observation.target_settlement_ms,
                second_ms,
                as_of_ms,
                reference_price: latest.price,
                signed_distance_to_strike_bps: (latest.price / observation.strike_price - 1.0)
                    * 10_000.0,
                aggressive_buy_notional: buy,
                aggressive_sell_notional: sell,
                trade_count: selected.len(),
                max_trade_notional: maximum,
                source_age_ms: second_ms - as_of_ms,
                sequence_continuous: true,
                valid: true,
                collector_protocol: observation.collector_protocol.clone(),
                collector_build_sha: observation.collector_build_sha.clone(),
                actionable: false,
            })?;
        }
    }
    Ok(())
}

fn live_status(
    recorder: &PathStructureRawRecorderV2,
    first_complete_window: i64,
    now_ms: i64,
) -> String {
    if let Some(active) = recorder.active_observations().next() {
        return active_status(
            clock(active.window_start_ms),
            clock(active.target_settlement_ms),
            countdown(active.target_settlement_ms - now_ms),
            recorder.state().observations.len(),
            recorder.state().settlements.len(),
        );
    }
    let next = first_complete_window.max(((now_ms + WINDOW_MS - 1) / WINDOW_MS) * WINDOW_MS);
    waiting_status(
        clock(next),
        clock(next + WINDOW_MS),
        countdown(next - now_ms),
        recorder.state().observations.len(),
        recorder.state().settlements.len(),
    )
}

fn active_status(
    start: String,
    settlement: String,
    remaining: String,
    observations: usize,
    settlements: usize,
) -> String {
    format!(
        "[路径] {}→{} | 剩余{} | 冻结{}/结算{}",
        start, settlement, remaining, observations, settlements
    )
}

fn waiting_status(
    start: String,
    settlement: String,
    remaining: String,
    observations: usize,
    settlements: usize,
) -> String {
    format!(
        "[等待] {}→{} | 剩余{} | 冻结{}/结算{}",
        start, settlement, remaining, observations, settlements
    )
}

fn clock(ms: i64) -> String {
    Utc.timestamp_millis_opt(ms)
        .single()
        .expect("valid timestamp")
        .with_timezone(&chrono::Local)
        .format("%H:%M:%S")
        .to_string()
}

fn countdown(remaining_ms: i64) -> String {
    let seconds = remaining_ms.max(0) / 1_000;
    format!("{:02}:{:02}", seconds / 60, seconds % 60)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settlement_values_are_operator_readable() {
        assert_eq!(
            display_path_class(PathStructureClassV1::RepeatedCross),
            "反复穿越"
        );
        assert_eq!(
            display_path_class(PathStructureClassV1::OneSidedDown),
            "单边下行"
        );
        assert_eq!(display_direction(Some(true), false), "UP");
        assert_eq!(display_direction(Some(false), false), "DOWN");
        assert_eq!(display_direction(None, true), "FLAT");
        assert_eq!(display_direction(None, false), "不可用");
        assert_eq!(display_bps(Some(11.138)), "11.14bps");
        assert_eq!(display_bps(None), "不可用");
        assert_eq!(display_yes_no(true), "是");
        assert_eq!(display_yes_no(false), "否");
    }

    #[test]
    fn collector_identity_is_protocol_versioned_and_content_addressed() {
        assert_eq!(
            PATH_STRUCTURE_RAW_COLLECTOR_PROTOCOL_V3,
            "ten_minute_path_structure_raw_collector.v3"
        );
        assert_eq!(COLLECTOR_BUILD_SHA.len(), 64);
        assert!(
            COLLECTOR_BUILD_SHA
                .bytes()
                .all(|byte| byte.is_ascii_hexdigit())
        );
    }

    #[test]
    fn live_heartbeat_stays_compact() {
        assert_eq!(
            active_status("16:30".into(), "16:40".into(), "05:06".into(), 31, 30,),
            "[路径] 16:30→16:40 | 剩余05:06 | 冻结31/结算30"
        );
        assert_eq!(
            waiting_status("16:40".into(), "16:50".into(), "00:03".into(), 31, 31,),
            "[等待] 16:40→16:50 | 剩余00:03 | 冻结31/结算31"
        );
    }

    #[test]
    fn repeated_identical_source_errors_are_silent() {
        let message = "Liquidity不可用 · path structure liquidity source is not execution-grade";
        assert!(should_report_error("", message));
        assert!(!should_report_error(message, message));
        assert!(should_report_error(
            message,
            "Liquidity不可用 · source timeout"
        ));
    }

    fn trade(id: u64, ts_ms: i64) -> AggTradeSnapshot {
        let ts = Utc.timestamp_millis_opt(ts_ms).single().unwrap();
        AggTradeSnapshot {
            aggregate_trade_id: Some(id),
            first_trade_id: Some(id),
            last_trade_id: Some(id),
            ts,
            price: 100.0 + id as f64,
            quantity: 1.0,
            aggressive_buy: true,
            exchange_event_time: Some(ts),
            transaction_time: Some(ts),
            local_received_at: ts,
            committed_frame: None,
        }
    }

    #[test]
    fn cold_start_without_a_reference_trade_skips_the_second_without_stopping() {
        let root = std::env::temp_dir().join(format!(
            "path-structure-raw-empty-second-{}-{}",
            std::process::id(),
            Utc::now().timestamp_nanos_opt().unwrap_or_default()
        ));
        let mut recorder = PathStructureRawRecorderV2::open(PathStructureRawRecorderConfigV2 {
            output_dir: root.clone(),
            created_at_ms: 600_000,
            config_hash: CONFIG_HASH.into(),
            label_policy: PathStructureRawLabelPolicyV2::default(),
        })
        .unwrap();
        recorder
            .record_observation(
                PathStructureRawObservationV2 {
                    schema_version: PATH_STRUCTURE_RAW_SCHEMA_V2.into(),
                    event_id: "path-raw-v2:BTCUSDT:600000".into(),
                    symbol: "BTCUSDT".into(),
                    window_start_ms: 600_000,
                    target_settlement_ms: 1_200_000,
                    observation_time_ms: 600_000,
                    strike_price: 100.0,
                    source_as_of_ms: 599_900,
                    source_age_ms: 100,
                    source_sequence_continuous: true,
                    config_hash: CONFIG_HASH.into(),
                    collector_protocol: PATH_STRUCTURE_RAW_COLLECTOR_PROTOCOL_V3.into(),
                    collector_build_sha: COLLECTOR_BUILD_SHA.clone(),
                    actionable: false,
                },
                600_000,
            )
            .unwrap();

        let result = record_due_seconds(
            &mut recorder,
            std::iter::empty::<&AggTradeSnapshot>(),
            601_000,
            3_000,
        );

        assert!(
            result.is_ok(),
            "an empty cold-start second is a gap, not a fatal error"
        );
        assert_eq!(recorder.state().settlements.len(), 0);
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn delayed_snapshot_backfills_every_due_second_from_cached_trades() {
        let root = std::env::temp_dir().join(format!(
            "path-structure-raw-catch-up-{}-{}",
            std::process::id(),
            Utc::now().timestamp_nanos_opt().unwrap_or_default()
        ));
        let mut recorder = PathStructureRawRecorderV2::open(PathStructureRawRecorderConfigV2 {
            output_dir: root.clone(),
            created_at_ms: 600_000,
            config_hash: CONFIG_HASH.into(),
            label_policy: PathStructureRawLabelPolicyV2::default(),
        })
        .unwrap();
        recorder
            .record_observation(
                PathStructureRawObservationV2 {
                    schema_version: PATH_STRUCTURE_RAW_SCHEMA_V2.into(),
                    event_id: "path-raw-v2:BTCUSDT:600000".into(),
                    symbol: "BTCUSDT".into(),
                    window_start_ms: 600_000,
                    target_settlement_ms: 1_200_000,
                    observation_time_ms: 600_000,
                    strike_price: 100.0,
                    source_as_of_ms: 599_900,
                    source_age_ms: 100,
                    source_sequence_continuous: true,
                    config_hash: CONFIG_HASH.into(),
                    collector_protocol: PATH_STRUCTURE_RAW_COLLECTOR_PROTOCOL_V3.into(),
                    collector_build_sha: COLLECTOR_BUILD_SHA.clone(),
                    actionable: false,
                },
                600_000,
            )
            .unwrap();
        let trades = [trade(1, 599_900), trade(2, 601_100), trade(3, 602_100)];

        record_due_seconds(&mut recorder, trades.iter(), 613_000, 3_000).unwrap();

        let csv =
            std::fs::read_to_string(root.join("path_structure_raw_trajectories_v2.csv")).unwrap();
        let seconds = csv
            .lines()
            .skip(1)
            .map(|line| line.split(',').nth(2).unwrap().parse::<i64>().unwrap())
            .collect::<Vec<_>>();
        assert_eq!(seconds, vec![600_000, 601_000, 602_000, 603_000]);
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn stale_second_waits_for_recovery_instead_of_becoming_immutable() {
        let root = std::env::temp_dir().join(format!(
            "path-structure-raw-recovery-{}-{}",
            std::process::id(),
            Utc::now().timestamp_nanos_opt().unwrap_or_default()
        ));
        let mut recorder = PathStructureRawRecorderV2::open(PathStructureRawRecorderConfigV2 {
            output_dir: root.clone(),
            created_at_ms: 600_000,
            config_hash: CONFIG_HASH.into(),
            label_policy: PathStructureRawLabelPolicyV2::default(),
        })
        .unwrap();
        recorder
            .record_observation(
                PathStructureRawObservationV2 {
                    schema_version: PATH_STRUCTURE_RAW_SCHEMA_V2.into(),
                    event_id: "path-raw-v2:BTCUSDT:600000".into(),
                    symbol: "BTCUSDT".into(),
                    window_start_ms: 600_000,
                    target_settlement_ms: 1_200_000,
                    observation_time_ms: 600_000,
                    strike_price: 100.0,
                    source_as_of_ms: 599_900,
                    source_age_ms: 100,
                    source_sequence_continuous: true,
                    config_hash: CONFIG_HASH.into(),
                    collector_protocol: PATH_STRUCTURE_RAW_COLLECTOR_PROTOCOL_V3.into(),
                    collector_build_sha: COLLECTOR_BUILD_SHA.clone(),
                    actionable: false,
                },
                600_000,
            )
            .unwrap();

        let stale = [trade(1, 599_900)];
        record_due_seconds(&mut recorder, stale.iter(), 614_000, 3_000).unwrap();
        assert_eq!(
            recorder.latest_trajectory_second("path-raw-v2:BTCUSDT:600000"),
            Some(602_000)
        );

        let recovered = [
            trade(1, 599_900),
            trade(2, 602_500),
            trade(3, 603_500),
            trade(4, 604_500),
        ];
        record_due_seconds(&mut recorder, recovered.iter(), 615_000, 3_000).unwrap();
        assert_eq!(
            recorder.latest_trajectory_second("path-raw-v2:BTCUSDT:600000"),
            Some(605_000)
        );
        let _ = std::fs::remove_dir_all(root);
    }
}
