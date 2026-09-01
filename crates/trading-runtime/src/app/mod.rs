use crate::{
    buffer::rolling::RollingBuffer,
    config::Config,
    exchange::binance_rest::BinanceRestClient,
    settlement::{SettlementDispatcher, SettlementKernel, SettlementTrade},
    state::classifier::{HealthStatus, HysteresisState},
    strategy::liquidity_link::StrategyLiquidityLink,
    types::{Candle, FundingPoint, LiveWindowState, MarketDecision, OiPoint},
};
use chrono::{DateTime, Utc};
use tokio::time::Duration;

mod alpha_context_samples;
mod alpha_context_settlement;
mod alpha_event_tape;
mod alpha_window_event;
mod bootstrap;
mod cross_market_probability;
mod cross_market_probability_settlement;
mod display;
mod liquidation_map;
mod liquidity_apply;
mod liquidity_events;
mod liquidity_readiness;
mod logging;
mod market_data;
mod market_stream;
mod microstructure;
mod microstructure_samples;
mod microstructure_settlement;
mod oi;
mod paper;
mod paper_csv;
mod paper_registration;
mod paper_settlement;
mod poly_two_leg_samples;
mod poly_two_leg_settlement;
mod polymarket_context;
mod polymarket_probability;
mod pre_strategy;
mod recorder;
mod retail_crowding;
mod runtime;
mod scan;
mod seed_recovery;
mod settlement_support;
pub mod ten_minute_m0_probability;
mod ten_minute_pricing;
mod ten_minute_pricing_settlement;
mod ten_minute_pricing_source;
mod warmup;

use alpha_context_samples::AlphaContextSampleCollector;
use alpha_event_tape::AlphaEventLiquidityTape;
use cross_market_probability::CrossMarketProbabilityCollector;
use liquidation_map::LiquidationZoneTracker;
use microstructure_samples::MicrostructureSampleCollector;
use paper::PendingAlphaPaperSettlement;
use poly_two_leg_samples::PolyTwoLegSampleCollector;
use polymarket_context::PolymarketResearchContextCollector;
pub use polymarket_probability::run_polymarket_probability_collector;
use recorder::RuntimeRecorder;
use ten_minute_m0_probability::M0ProbabilityRuntime;
use ten_minute_pricing::TenMinutePricingCollector;
pub use ten_minute_pricing_source::run_ten_minute_pricing_source;
use warmup::WarmupStatus;
#[cfg(test)]
use warmup::{futures_1m_warmup_required, spot_1m_warmup_required};

#[cfg(test)]
use crate::open_interest::fetch_open_interest_with_retries;
#[cfg(test)]
use display::tests::format_legacy_scan_decision_cn;
#[cfg(test)]
#[allow(unused_imports)]
use display::{
    append_polymarket_status_cn, cn_data_health, cn_direction,
    format_estimated_liquidation_map_compact, format_liquidity_diagnostics_cn,
    format_retail_crowding_event_compact, format_scan_decision_cn, format_scan_reasons,
    format_stable_retail_crowding_compact, format_strategy_heartbeat_cn,
    should_emit_realtime_display, style_terminal_pulse,
};
#[cfg(test)]
use liquidity_apply::{
    apply_liquidity_snapshot_to_decision, apply_realtime_fallback_snapshot_to_decision,
    update_live_window_realtime_price,
};
#[cfg(test)]
use liquidity_readiness::{
    liquidity_readiness_diagnostics, liquidity_readiness_diagnostics_with_decision,
    mark_waiting_for_high_confidence, wait_for_high_confidence_snapshot,
};
#[cfg(test)]
use market_stream::market_stream_reconnect_delay_for_attempt;
#[cfg(test)]
use market_stream::market_stream_urls;
#[cfg(test)]
use paper::{alpha_paper_outcome, format_alpha_paper_terminal_settlement};
#[cfg(test)]
use paper_csv::{AlphaPaperSettlementCsvRow, append_alpha_paper_settlement_csv};
#[cfg(test)]
use paper_registration::{
    alpha_paper_registration_blockers, alpha_registration_freshness_blockers,
};

#[cfg(test)]
use market_data::initialize_live_window;
#[cfg(test)]
use market_data::{due_scan_key, quiet_ticks_enabled};
#[cfg(test)]
use runtime::{
    quiet_heartbeat_first_tick_delay_secs, quiet_heartbeat_interval_secs,
    realtime_alpha_fallback_interval_ms,
};
#[cfg(test)]
use warmup::closed_recent_seed;
#[cfg(test)]
use warmup::push_closed_candle;

const MAX_ALPHA_PRICE_AGE: Duration = Duration::from_secs(2);
const MAX_ALPHA_LIQUIDITY_AGE: Duration = Duration::from_secs(2);

pub async fn run(
    config: Config,
    liquidity_link: StrategyLiquidityLink,
    quiet_startup: bool,
) -> anyhow::Result<()> {
    if quiet_startup {
        let summary = format_quiet_runtime_startup(&config);
        println!(
            "{}",
            display::style_terminal_pulse(&summary, display::terminal_effects_enabled())
        );
    } else {
        println!(
            "[startup] bootstrapping pair={} contract_type={} spot_symbol={} dry_run={}",
            config.futures_pair, config.futures_contract_type, config.spot_symbol, config.dry_run
        );
    }
    let mut app = App::bootstrap(config, liquidity_link, quiet_startup).await?;
    app.print_startup_summary();
    app.run().await
}

struct App {
    config: Config,
    rest: BinanceRestClient,
    futures_1m: RollingBuffer<Candle>,
    futures_5m: RollingBuffer<Candle>,
    futures_15m: RollingBuffer<Candle>,
    spot_1m: RollingBuffer<Candle>,
    oi_points: RollingBuffer<OiPoint>,
    funding_points: Vec<FundingPoint>,
    liquidity_link: StrategyLiquidityLink,
    latest_wall_v2_snapshot: Option<trading_core::liquidity_wall_v2::LiquidityApiSnapshotV2>,
    live_window: LiveWindowState,
    health: HealthStatus,
    hysteresis: HysteresisState,
    last_scan_key: Option<(i64, u32)>,
    last_idle_display_minute: Option<i64>,
    alpha_paper_kernel_registrations: Vec<PendingAlphaPaperSettlement>,
    alpha_registration_ready_since: Option<DateTime<Utc>>,
    storage_maintenance: Option<crate::storage::StorageMaintenance>,
    storage_maintenance_task: Option<tokio::task::JoinHandle<()>>,
    alpha_event_tape: AlphaEventLiquidityTape,
    alpha_window_events: crate::alpha::AlphaWindowEventTracker,
    alpha_context_samples: AlphaContextSampleCollector,
    microstructure_sample_collector: MicrostructureSampleCollector,
    polymarket_research_context: PolymarketResearchContextCollector,
    cross_market_probability: CrossMarketProbabilityCollector,
    ten_minute_pricing: TenMinutePricingCollector,
    ten_minute_m0_probability: M0ProbabilityRuntime,
    poly_two_leg_samples: PolyTwoLegSampleCollector,
    alpha_paper_settled: usize,
    alpha_paper_wins: usize,
    latest_estimated_liquidation_map: Option<crate::liquidation_map::EstimatedLiquidationMap>,
    latest_market_regime: crate::types::MarketRegimeSnapshot,
    latest_heartbeat_decision: Option<display::HeartbeatDecisionSnapshot>,
    latest_retail_crowding: Option<crate::observation::retail_crowding::RetailCrowdingSnapshot>,
    retail_crowding_display: retail_crowding::RetailCrowdingDisplayTracker,
    runtime_recorder: RuntimeRecorder,
    long_liquidation_zone_tracker: LiquidationZoneTracker,
    short_liquidation_zone_tracker: LiquidationZoneTracker,
    quiet_startup: bool,
    settlement_kernel: SettlementKernel,
    settlement_dispatcher: SettlementDispatcher,
    settlement_maintenance_task: Option<tokio::task::JoinHandle<()>>,
}

impl App {
    fn print_startup_summary(&self) {
        let settlement_summary = if self.quiet_startup {
            format_quiet_settlement_startup_summary(self)
        } else {
            format_settlement_startup_summary(self)
        };
        match settlement_summary {
            Ok(summary) if self.quiet_startup => println!(
                "{}",
                display::style_terminal_pulse(&summary, display::terminal_effects_enabled())
            ),
            Ok(summary) => println!("{summary}"),
            Err(error) => tracing::warn!("failed to format settlement startup health: {error:#}"),
        }
        if self.quiet_startup {
            let summary = format_quiet_startup_summary(self);
            println!(
                "{}",
                display::style_terminal_pulse(&summary, display::terminal_effects_enabled())
            );
            return;
        }
        println!(
            "[startup] futures_1m={} futures_5m={} futures_15m={} spot_1m={} oi={} minute_in_window={} window_ret={:.4} dry_run={}",
            self.futures_1m.len(),
            self.futures_5m.len(),
            self.futures_15m.len(),
            self.spot_1m.len(),
            self.oi_points.len(),
            self.live_window.minute_in_window,
            self.live_window.window_ret,
            self.config.dry_run
        );
        println!(
            "[startup] realtime_alpha_interval_ms={} event_window={}m log_path={}",
            self.config.alpha.evaluation_interval_ms,
            crate::event_contract::EVENT_WINDOW_MINUTES,
            self.config.alert.decision_log_path
        );
    }

    fn observe_liquidity_snapshot(
        &mut self,
        snapshot: &crate::liquidity::service::contracts::LiquidityApiSnapshotV1,
    ) {
        let settlement_trades = snapshot
            .snapshot
            .recent_agg_trades
            .iter()
            .filter_map(|trade| {
                let aggregate_trade_id = trade.aggregate_trade_id?;
                Some(SettlementTrade {
                    aggregate_trade_id: i64::try_from(aggregate_trade_id).ok()?,
                    event_ts_ms: trade.ts.timestamp_millis(),
                    price: trade.price,
                    source: "AggTradeLast".into(),
                    aggressive_buy: Some(trade.aggressive_buy),
                })
            })
            .collect::<Vec<_>>();
        if let Err(error) = self.settlement_kernel.observe_trades(settlement_trades) {
            tracing::warn!("failed to submit trades to settlement kernel: {error:#}");
        }
        let dispatch_report = match self
            .settlement_dispatcher
            .dispatch_due_report(snapshot.generated_at.timestamp_millis())
        {
            Ok(report) => Some(report),
            Err(error) => {
                tracing::warn!("failed to dispatch settlement results: {error:#}");
                None
            }
        };
        if let Some(report) = &dispatch_report {
            for result in &report.acknowledged_results {
                if result
                    .settlement_id
                    .as_str()
                    .starts_with("cross_market_probability:")
                    && let Err(error) = self
                        .cross_market_probability
                        .apply_acknowledged_result(result)
                {
                    tracing::warn!("failed to apply acknowledged XPA-10M domain event: {error:#}");
                }
                if !result.settlement_id.as_str().starts_with("alpha_paper:") {
                    continue;
                }
                match serde_json::from_value::<paper_settlement::AlphaPaperAdapterResult>(
                    result.result_json.clone(),
                ) {
                    Ok(result) => {
                        self.alpha_paper_kernel_registrations
                            .retain(|sample| sample.signal_id != result.row.signal_id);
                        if result.row.timely {
                            self.alpha_paper_settled = self.alpha_paper_settled.saturating_add(1);
                            self.alpha_paper_wins = self
                                .alpha_paper_wins
                                .saturating_add(usize::from(result.row.win == Some(true)));
                        }
                    }
                    Err(error) => {
                        tracing::warn!(
                            "failed to decode acknowledged alpha paper result: {error:#}"
                        );
                    }
                }
            }
            if self.quiet_startup {
                for notification in &report.notifications {
                    println!(
                        "{}",
                        display::style_terminal_pulse(
                            notification,
                            display::terminal_effects_enabled()
                        )
                    );
                }
            }
        }
        self.alpha_event_tape.observe_snapshot(snapshot);
        let sample_refs = self
            .microstructure_sample_collector
            .observe_snapshot_with_kernel(snapshot, &mut self.settlement_kernel);
        self.polymarket_research_context
            .observe_samples(&sample_refs);
    }
}

fn format_settlement_startup_summary(app: &App) -> anyhow::Result<String> {
    let diagnostics = app.settlement_kernel.store().diagnostics()?;
    let health = crate::settlement::load_health(
        app.settlement_kernel.store(),
        chrono::Utc::now().timestamp_millis(),
    )?;
    let modes = crate::config::SettlementLane::ALL
        .into_iter()
        .map(|lane| format!("{}=kernel", lane.as_str()))
        .collect::<Vec<_>>()
        .join(",");
    let unacknowledged = health
        .unacknowledged
        .map(|count| count.to_string())
        .unwrap_or_else(|| "unknown".to_string());
    Ok(format!(
        "结算控制面：db={} | journal_mode={} foreign_keys={} quick_check={} | {} | pending={} overdue={} retry={} quarantined={} unacked={} stats={} degraded={} | trace: cargo run -- settlement-trace --id <settlement-or-trace-id>",
        app.config.settlement.database_path,
        diagnostics.journal_mode,
        diagnostics.foreign_keys,
        diagnostics.quick_check,
        modes,
        health.pending,
        health.overdue,
        health.retryable_error,
        health.quarantined,
        unacknowledged,
        health.statistics_status,
        health.degraded,
    ))
}

fn format_quiet_runtime_startup(config: &Config) -> String {
    let mode = if config.dry_run { "DRY-RUN" } else { "LIVE" };
    format!(
        "[RUNTIME] {} {} · {} · LIQUIDITY LINKED",
        config.futures_pair, config.futures_contract_type, mode
    )
}

fn format_quiet_settlement_startup_summary(app: &App) -> anyhow::Result<String> {
    let diagnostics = app.settlement_kernel.store().diagnostics()?;
    let health = crate::settlement::load_health(
        app.settlement_kernel.store(),
        chrono::Utc::now().timestamp_millis(),
    )?;
    Ok(format!(
        "[SETTLEMENT] {}/{} · pending {} · overdue {} · retry {} · lanes {}",
        diagnostics.journal_mode.to_uppercase(),
        diagnostics.quick_check.to_uppercase(),
        health.pending,
        health.overdue,
        health.retryable_error,
        "KERNEL",
    ))
}

fn format_quiet_startup_summary(app: &App) -> String {
    let ids = crate::alpha::AlphaRegistry::all_from_config(&app.config).rule_ids();
    let count = |stage| {
        ids.iter()
            .filter(|id| app.config.alpha.stage_for_rule_id(**id) == Some(stage))
            .count()
    };
    let live_count = count(crate::config::AlphaRuleStage::Live);
    let paper_count = count(crate::config::AlphaRuleStage::Paper);
    let research_count = count(crate::config::AlphaRuleStage::Research);
    let xpa = if app.config.cross_market_probability.enabled {
        "XPA 10m"
    } else {
        "XPA off"
    };
    let pricing = if app.config.ten_minute_pricing.enabled {
        "TMP aligned"
    } else {
        "TMP off"
    };
    let poly_two_leg = if app.config.poly_two_leg_research.enabled {
        "POLY 2x5m"
    } else {
        "POLY off"
    };
    format!(
        "[STRATEGY] LIVE {} · PAPER {} · RESEARCH {} · {} · {} · {}",
        live_count, paper_count, research_count, xpa, pricing, poly_two_leg,
    )
}

fn append_warmup_progress_reason(decision: &mut MarketDecision, warmup: Option<&WarmupStatus>) {
    let Some(warmup) = warmup else {
        return;
    };
    if warmup.is_complete() {
        decision
            .reasons
            .retain(|reason| !is_warmup_progress_reason(reason));
        return;
    }
    decision
        .reasons
        .retain(|reason| !is_warmup_progress_reason(reason));
    decision.reasons.push(format!(
        "K线背景提示：{}；仅提示，不阻断实时盘口/Alpha/样本收集",
        warmup.progress_label().replace(", ", "，")
    ));
}

fn is_warmup_progress_reason(reason: &str) -> bool {
    reason.starts_with("样本提示：") || reason.starts_with("K线背景提示：")
}

fn concise_error(err: &anyhow::Error) -> String {
    crate::error::concise_error(err)
}

#[cfg(test)]
mod tests;
