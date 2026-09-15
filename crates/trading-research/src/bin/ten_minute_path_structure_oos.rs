use std::{
    collections::BTreeMap,
    io::{self, Write},
    path::PathBuf,
    thread,
    time::Duration,
};

use anyhow::{Context, ensure};
use chrono::Utc;
use clap::Parser;
use serde::{Deserialize, Serialize};
use trading_core::{
    path_risk_v2_features::PathRiskV2TradeV1,
    path_structure::{
        PATH_STRUCTURE_SCHEMA_V1, PathStructureLabelPolicyV1, PathStructurePhaseV1,
        PathStructureTrajectoryPointV1,
    },
};
use trading_infra::{
    observability::{
        HealthState, ModuleDescriptor, ModuleKind, ObservabilityLayer, init_process_observability,
    },
    path_structure_sources::PathStructureLiquidityClient,
    process_lock::RecoverablePidLock,
    storage::atomic_json,
};
use trading_research::{
    ten_minute_path_risk_v2::{PathRiskV2FutureOosStateV2, PathRiskV2Phase, VolatilityRegimeV1},
    ten_minute_path_structure::{
        PathStructureFreezeInputV1, PathStructureRecorderConfigV1, PathStructureRecorderV1,
        build_path_structure_coverage_report, build_path_structure_observation,
    },
};

const HISTORY_MS: i64 = 181_000;
const IDENTITY_FILE: &str = "path_structure_identity_v1.json";
const REPORT_FILE: &str = "path_structure_report_v1.json";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct PathStructureIdentityV1 {
    schema_version: String,
    liquidity_url: String,
    path_state: PathBuf,
    config_hash: String,
    actionable: bool,
}

#[derive(Debug, Parser)]
#[command(
    about = "Collect causal M2/M3 path structure observations and trajectories (research only)"
)]
struct Args {
    #[arg(long, default_value = "http://127.0.0.1:8787/v1/liquidity/snapshot")]
    liquidity_url: String,
    #[arg(long)]
    path_state: PathBuf,
    #[arg(long)]
    output_dir: PathBuf,
    #[arg(long, default_value_t = 250)]
    interval_ms: u64,
    #[arg(long, default_value_t = 3_000)]
    maximum_source_age_ms: i64,
    #[arg(long)]
    once: bool,
}

fn main() -> anyhow::Result<()> {
    let args = Args::parse();
    let observability = init_process_observability("ten-minute-path-structure-oos")?;
    let research_module = observability.module(ModuleDescriptor::new(
        "path-structure",
        ObservabilityLayer::Research,
        env!("CARGO_PKG_VERSION"),
        ModuleKind::ResearchTask,
    ));
    let source_module = observability.module(ModuleDescriptor::new(
        "path-structure-source",
        ObservabilityLayer::Analysis,
        env!("CARGO_PKG_VERSION"),
        ModuleKind::Analyzer,
    ));
    source_module.health(HealthState::Healthy, "path liquidity source initialized");
    research_module.health(HealthState::Healthy, "path structure collector initialized");
    ensure!(args.interval_ms > 0, "interval-ms must be positive");
    ensure!(
        args.maximum_source_age_ms >= 0,
        "maximum-source-age-ms must be non-negative"
    );
    std::fs::create_dir_all(&args.output_dir)?;
    let _lock = RecoverablePidLock::acquire(
        &args.output_dir.join("path_structure_runtime_v1.lock"),
        "ten-minute path structure Future OOS",
    )?;
    let identity = PathStructureIdentityV1 {
        schema_version: "ten_minute_path_structure_identity.v1".into(),
        liquidity_url: args.liquidity_url.clone(),
        path_state: args.path_state.clone(),
        config_hash: "path-structure-live-v1-default".into(),
        actionable: false,
    };
    let identity_path = args.output_dir.join(IDENTITY_FILE);
    if identity_path.exists() {
        let existing: PathStructureIdentityV1 = atomic_json::read(&identity_path)?;
        ensure!(
            existing == identity,
            "Path Structure output identity changed; use a new output directory"
        );
    } else {
        atomic_json::write_pretty_durable_new(&identity_path, &identity)?;
    }
    let now_ms = Utc::now().timestamp_millis();
    let mut recorder = PathStructureRecorderV1::open(PathStructureRecorderConfigV1 {
        output_dir: args.output_dir.clone(),
        created_at_ms: now_ms,
        config_hash: "path-structure-live-v1-default".into(),
        label_policy: PathStructureLabelPolicyV1::default(),
    })?;
    let client = PathStructureLiquidityClient::new(
        args.liquidity_url,
        Duration::from_millis(args.interval_ms.max(1_000)),
    )?;
    let mut trades = BTreeMap::<u64, PathRiskV2TradeV1>::new();
    let mut last_wait_status = String::new();
    let mut last_live_status_second = i64::MIN;
    println!("[启动] Path Structure V1 · 仅采集路径结构 · RESEARCH ONLY · NO TRADE");
    loop {
        let now_ms = Utc::now().timestamp_millis();
        let facts = match client.fetch_fresh(now_ms, args.maximum_source_age_ms) {
            Ok(facts) => facts,
            Err(error) => {
                show_wait_once(
                    &mut last_wait_status,
                    format!("Liquidity不可用 · {error:#}"),
                );
                if args.once {
                    return Err(error);
                }
                thread::sleep(Duration::from_millis(args.interval_ms));
                continue;
            }
        };
        for trade in facts.recent_agg_trades {
            if let Some(id) = trade.aggregate_trade_id {
                trades.insert(
                    id,
                    PathRiskV2TradeV1 {
                        aggregate_trade_id: id,
                        timestamp_ms: trade.ts.timestamp_millis(),
                        price: trade.price,
                        quantity: trade.quantity,
                        aggressive_buy: trade.aggressive_buy,
                    },
                );
            }
        }
        let cutoff = now_ms - HISTORY_MS - 10_000;
        trades.retain(|_, trade| trade.timestamp_ms >= cutoff);
        let ordered = trades.values().copied().collect::<Vec<_>>();
        let path_state: PathRiskV2FutureOosStateV2 = match atomic_json::read(&args.path_state)
            .with_context(|| format!("read Path Risk state {}", args.path_state.display()))
        {
            Ok(state) => state,
            Err(error) => {
                show_wait_once(
                    &mut last_wait_status,
                    format!("PathRisk状态不可用 · {error:#}"),
                );
                if args.once {
                    return Err(error);
                }
                thread::sleep(Duration::from_millis(args.interval_ms));
                continue;
            }
        };
        match freeze_due(&mut recorder, &path_state, &ordered, now_ms) {
            Ok(()) => last_wait_status.clear(),
            Err(error) => {
                show_wait_once(&mut last_wait_status, format!("实时历史预热中 · {error:#}"))
            }
        }
        if let Err(error) = record_active_points(&mut recorder, &ordered, now_ms) {
            show_wait_once(&mut last_wait_status, format!("逐秒轨迹等待 · {error:#}"));
        }
        let settled = recorder.settle_due(now_ms)?;
        let report = build_path_structure_coverage_report(recorder.state(), now_ms)?;
        atomic_json::write_pretty_durable(&args.output_dir.join(REPORT_FILE), &report)?;
        if settled > 0 {
            println!(
                "\r\x1b[2K[路径结算] 新增={} · 可训练={} · 总结算={}",
                settled, report.trainable_settlements, report.settled_observations
            );
        }
        if args.once {
            println!(
                "[累计] 冻结={} · 结算={} · 可训练={} · 门禁={}/{}",
                report.recorded_observations,
                report.settled_observations,
                report.trainable_settlements,
                report.trainable_settlements,
                report.training_gate.minimum_total
            );
            break;
        }
        let live_status_second = now_ms / 1_000;
        if live_status_second != last_live_status_second {
            let window_start_ms = (now_ms / 600_000) * 600_000;
            let m2_frozen = recorder.state().observations.iter().any(|observation| {
                observation.window_start_ms == window_start_ms
                    && observation.phase == PathStructurePhaseV1::M2
            });
            let m3_frozen = recorder.state().observations.iter().any(|observation| {
                observation.window_start_ms == window_start_ms
                    && observation.phase == PathStructurePhaseV1::M3
            });
            let history_coverage_ms = ordered
                .first()
                .map_or(0, |trade| now_ms.saturating_sub(trade.timestamp_ms))
                .clamp(0, HISTORY_MS);
            print!(
                "\r\x1b[2K{}",
                format_live_status(
                    now_ms,
                    history_coverage_ms,
                    m2_frozen,
                    m3_frozen,
                    report.recorded_observations,
                    report.settled_observations,
                )
            );
            io::stdout().flush()?;
            last_live_status_second = live_status_second;
        }
        thread::sleep(Duration::from_millis(args.interval_ms));
    }
    Ok(())
}

fn freeze_due(
    recorder: &mut PathStructureRecorderV1,
    path_state: &PathRiskV2FutureOosStateV2,
    trades: &[PathRiskV2TradeV1],
    now_ms: i64,
) -> anyhow::Result<()> {
    for phase in [PathStructurePhaseV1::M2, PathStructurePhaseV1::M3] {
        let window_start_ms = (now_ms / 600_000) * 600_000;
        let scheduled_ms = window_start_ms + phase.elapsed_ms();
        if !(scheduled_ms..=scheduled_ms + 1_000).contains(&now_ms) {
            continue;
        }
        let Some(event) = path_state.events.iter().rev().find(|event| {
            event.prediction.window_start_ms == window_start_ms
                && path_phase(event.prediction.phase) == phase
                && event.prediction.observation_time_ms.abs_diff(scheduled_ms) <= 1_000
        }) else {
            continue;
        };
        let strike_price = trades
            .iter()
            .rev()
            .find(|trade| trade.timestamp_ms <= window_start_ms)
            .map(|trade| trade.price)
            .context("window strike trade is unavailable")?;
        let frozen_m2 = if phase == PathStructurePhaseV1::M3 {
            recorder
                .state()
                .observations
                .iter()
                .find(|observation| {
                    observation.window_start_ms == window_start_ms
                        && observation.phase == PathStructurePhaseV1::M2
                })
                .cloned()
        } else {
            None
        };
        let prediction = &event.prediction;
        let observation = build_path_structure_observation(PathStructureFreezeInputV1 {
            event_id: format!("path-structure:{window_start_ms}:{}", phase_name(phase)),
            phase,
            window_start_ms,
            target_settlement_ms: window_start_ms + 600_000,
            observation_time_ms: scheduled_ms,
            strike_price,
            path_upper_bps: prediction.upper_bps,
            path_lower_bps: prediction.lower_bps,
            path_predicted_scale_bps: prediction.predicted_scale_bps,
            volatility_regime: regime_name(prediction.regime).into(),
            pricing_source_identity: format!("liquidity-trades:{}", scheduled_ms),
            path_source_identity: event.record_id.clone(),
            source_as_of_ms: scheduled_ms,
            source_sequence_continuous: true,
            source_coverage_ratio: 1.0,
            config_hash: "path-structure-live-v1-default".into(),
            max_observation_age_ms: 1_000,
            trades: trades.to_vec(),
            frozen_m2,
        })?;
        if recorder.record_observation(observation, now_ms)? {
            println!(
                "\r\x1b[2K[路径冻结 {}] {}→{} · 后续逐秒记录至结算",
                phase_name(phase).to_uppercase(),
                clock(window_start_ms),
                clock(window_start_ms + 600_000)
            );
        }
    }
    Ok(())
}

fn record_active_points(
    recorder: &mut PathStructureRecorderV1,
    trades: &[PathRiskV2TradeV1],
    now_ms: i64,
) -> anyhow::Result<()> {
    let second_ms = (now_ms / 1_000) * 1_000;
    let active = recorder.active_observations().cloned().collect::<Vec<_>>();
    for observation in active {
        if second_ms < observation.observation_time_ms
            || second_ms > observation.target_settlement_ms
        {
            continue;
        }
        let recent = trades
            .iter()
            .filter(|trade| {
                trade.timestamp_ms > second_ms - 1_000 && trade.timestamp_ms <= second_ms
            })
            .collect::<Vec<_>>();
        let latest = trades
            .iter()
            .rev()
            .find(|trade| trade.timestamp_ms <= second_ms)
            .context("trajectory reference trade is unavailable")?;
        let (buy, sell, max_trade) = recent.iter().fold(
            (0.0_f64, 0.0_f64, 0.0_f64),
            |(buy, sell, max_trade), trade| {
                let notional = trade.price * trade.quantity;
                if trade.aggressive_buy {
                    (buy + notional, sell, max_trade.max(notional))
                } else {
                    (buy, sell + notional, max_trade.max(notional))
                }
            },
        );
        recorder.record_trajectory(PathStructureTrajectoryPointV1 {
            schema_version: PATH_STRUCTURE_SCHEMA_V1.into(),
            event_id: observation.event_id,
            phase: observation.phase,
            window_start_ms: observation.window_start_ms,
            target_settlement_ms: observation.target_settlement_ms,
            second_ms,
            as_of_ms: latest.timestamp_ms,
            reference_price: latest.price,
            signed_distance_to_strike_bps: (latest.price / observation.strike_price - 1.0)
                * 10_000.0,
            aggressive_buy_notional: buy,
            aggressive_sell_notional: sell,
            trade_count: recent.len(),
            max_trade_notional: max_trade,
            source_age_ms: second_ms - latest.timestamp_ms,
            sequence_continuous: true,
            valid: true,
            actionable: false,
        })?;
    }
    Ok(())
}

const fn path_phase(phase: PathRiskV2Phase) -> PathStructurePhaseV1 {
    match phase {
        PathRiskV2Phase::M2 => PathStructurePhaseV1::M2,
        PathRiskV2Phase::M3 => PathStructurePhaseV1::M3,
    }
}

const fn phase_name(phase: PathStructurePhaseV1) -> &'static str {
    match phase {
        PathStructurePhaseV1::M2 => "m2",
        PathStructurePhaseV1::M3 => "m3",
    }
}

const fn regime_name(regime: VolatilityRegimeV1) -> &'static str {
    match regime {
        VolatilityRegimeV1::Low => "low",
        VolatilityRegimeV1::Medium => "medium",
        VolatilityRegimeV1::High => "high",
    }
}

fn clock(timestamp_ms: i64) -> String {
    chrono::DateTime::from_timestamp_millis(timestamp_ms)
        .map(|time| {
            time.with_timezone(&chrono::Local)
                .format("%H:%M:%S")
                .to_string()
        })
        .unwrap_or_else(|| "--:--:--".into())
}

fn show_wait_once(last: &mut String, status: String) {
    if *last != status {
        println!("\r\x1b[2K[等待] {status}");
        *last = status;
    }
}

fn format_live_status(
    now_ms: i64,
    history_coverage_ms: i64,
    m2_frozen: bool,
    m3_frozen: bool,
    recorded_observations: usize,
    settled_observations: usize,
) -> String {
    let window_start_ms = (now_ms / 600_000) * 600_000;
    let settlement_ms = window_start_ms + 600_000;
    format!(
        "[实时] {}→{} · 历史={}/03:01 · M2={} · M3={} · 结算倒计时={} · 冻结={} · 结算={}",
        clock(window_start_ms),
        clock(settlement_ms),
        duration_clock(history_coverage_ms),
        if m2_frozen { "已冻结" } else { "等待" },
        if m3_frozen { "已冻结" } else { "等待" },
        duration_clock(settlement_ms.saturating_sub(now_ms)),
        recorded_observations,
        settled_observations,
    )
}

fn duration_clock(duration_ms: i64) -> String {
    let seconds = duration_ms.max(0) / 1_000;
    format!("{:02}:{:02}", seconds / 60, seconds % 60)
}

#[cfg(test)]
mod tests {
    use super::format_live_status;

    #[test]
    fn live_status_shows_history_phase_and_settlement_progress() {
        let status = format_live_status(1_500_000, 181_000, true, false, 1, 0);
        assert!(status.contains("历史=03:01/03:01"));
        assert!(status.contains("M2=已冻结"));
        assert!(status.contains("M3=等待"));
        assert!(status.contains("结算倒计时=05:00"));
        assert!(status.contains("冻结=1 · 结算=0"));
    }

    #[test]
    fn live_status_clamps_incomplete_history_and_expired_countdown() {
        let status = format_live_status(1_201_500, 42_000, false, false, 0, 0);
        assert!(status.contains("历史=00:42/03:01"));
        assert!(status.contains("结算倒计时=09:58"));
    }
}
