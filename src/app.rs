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
pub(crate) use crate::storage::csv_writer;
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
mod settlement_reconciliation;
pub mod ten_minute_m0_cli;
pub mod ten_minute_m0_lead5m_oos_cli;
pub mod ten_minute_m0_probability;
mod ten_minute_pricing;
mod ten_minute_pricing_settlement;
mod warmup;

use alpha_context_samples::AlphaContextSampleCollector;
use alpha_event_tape::AlphaEventLiquidityTape;
use cross_market_probability::CrossMarketProbabilityCollector;
use liquidation_map::LiquidationZoneTracker;
use microstructure_samples::MicrostructureSampleCollector;
use paper::PendingAlphaPaperSettlement;
#[cfg(test)]
use paper::load_pending_alpha_paper_settlements;
use poly_two_leg_samples::PolyTwoLegSampleCollector;
use polymarket_context::PolymarketResearchContextCollector;
pub use polymarket_probability::run_polymarket_probability_collector;
use recorder::RuntimeRecorder;
use ten_minute_m0_probability::M0ProbabilityRuntime;
use ten_minute_pricing::TenMinutePricingCollector;
use warmup::WarmupStatus;
#[cfg(test)]
use warmup::{futures_1m_warmup_required, spot_1m_warmup_required};

#[cfg(test)]
use crate::open_interest::fetch_open_interest_with_retries;
#[cfg(test)]
#[allow(unused_imports)]
use display::{
    append_polymarket_status_cn, cn_data_health, cn_direction,
    format_estimated_liquidation_map_compact, format_legacy_scan_decision_cn,
    format_liquidity_diagnostics_cn, format_retail_crowding_event_compact, format_scan_decision_cn,
    format_scan_reasons, format_stable_retail_crowding_compact, format_strategy_heartbeat_cn,
    is_strategy_data_wait_reason, should_emit_realtime_display, style_terminal_pulse,
};
#[cfg(test)]
use liquidity_apply::{
    apply_liquidity_snapshot_to_decision, apply_realtime_fallback_snapshot_to_decision,
    update_live_window_realtime_price,
};
#[cfg(test)]
use liquidity_readiness::{
    high_confidence_snapshot_can_feed_strategy, liquidity_readiness_diagnostics,
    liquidity_readiness_diagnostics_with_decision, mark_waiting_for_high_confidence,
    missing_liquidity_feeds, wait_for_high_confidence_snapshot,
};
#[cfg(test)]
use market_stream::market_stream_reconnect_delay_for_attempt;
#[cfg(test)]
use market_stream::market_stream_urls;
#[cfg(test)]
use paper::{
    alpha_paper_outcome, format_alpha_paper_terminal_settlement,
    format_pending_alpha_paper_restore_summary,
};
#[cfg(test)]
use paper_csv::{AlphaPaperSettlementCsvRow, append_alpha_paper_settlement_csv};
#[cfg(test)]
use paper_registration::{
    alpha_paper_registration_blockers, alpha_registration_freshness_blockers,
};

#[cfg(test)]
use crate::liquidity::domain::types::{DataConfidence, OrderBookStatus};
#[cfg(test)]
use crate::market_structure::evaluate_market_structure;
#[cfg(test)]
use crate::types::{AlertSeverity, DataHealth, MarketAdvice};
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
    live_window: LiveWindowState,
    health: HealthStatus,
    hysteresis: HysteresisState,
    last_scan_key: Option<(i64, u32)>,
    last_idle_display_minute: Option<i64>,
    pending_alpha_paper_settlements: Vec<PendingAlphaPaperSettlement>,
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
            if let Some(summary) = paper::format_pending_alpha_paper_restore_summary(
                &self.pending_alpha_paper_settlements,
                chrono::Utc::now().timestamp_millis(),
            ) {
                println!("{summary}");
            }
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
        let settlement_enabled = crate::config::SettlementLane::ALL.into_iter().any(|lane| {
            self.config.settlement.mode(lane) != crate::config::SettlementLaneMode::Legacy
        });
        let dispatch_report = if settlement_enabled {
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
            match self
                .settlement_dispatcher
                .dispatch_due_report(snapshot.generated_at.timestamp_millis())
            {
                Ok(report) => Some(report),
                Err(error) => {
                    tracing::warn!("failed to dispatch settlement results: {error:#}");
                    None
                }
            }
        } else {
            None
        };
        if let Some(report) = &dispatch_report {
            let cross_market_mode = self
                .config
                .settlement
                .mode(crate::config::SettlementLane::CrossMarketProbability);
            if cross_market_mode == crate::config::SettlementLaneMode::Kernel {
                for result in &report.acknowledged_results {
                    if result
                        .settlement_id
                        .as_str()
                        .starts_with("cross_market_probability:")
                        && let Err(error) = self
                            .cross_market_probability
                            .apply_acknowledged_result(result)
                    {
                        tracing::warn!(
                            "failed to apply acknowledged XPA-10M domain event: {error:#}"
                        );
                    }
                }
            }
            let alpha_paper_mode = self
                .config
                .settlement
                .mode(crate::config::SettlementLane::AlphaPaper);
            if alpha_paper_mode == crate::config::SettlementLaneMode::Kernel {
                for result in &report.acknowledged_results {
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
                                self.alpha_paper_settled =
                                    self.alpha_paper_settled.saturating_add(1);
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
        let alpha_paper_mode = self
            .config
            .settlement
            .mode(crate::config::SettlementLane::AlphaPaper);
        if alpha_paper_mode != crate::config::SettlementLaneMode::Kernel {
            match self.observe_alpha_paper_agg_trades(&snapshot.snapshot.recent_agg_trades) {
                Ok(settlements)
                    if alpha_paper_mode == crate::config::SettlementLaneMode::Shadow =>
                {
                    for settlement in settlements {
                        let result = match self
                            .settlement_dispatcher
                            .store()
                            .result(&settlement.compatibility.settlement_id)
                        {
                            Ok(Some(result)) => result,
                            Ok(None) => {
                                tracing::warn!(
                                    settlement_id = %settlement.compatibility.settlement_id,
                                    "alpha paper shadow result is not available"
                                );
                                continue;
                            }
                            Err(error) => {
                                tracing::warn!(
                                    "failed to load alpha paper shadow result: {error:#}"
                                );
                                continue;
                            }
                        };
                        let kernel_result = match serde_json::from_value::<
                            paper_settlement::AlphaPaperAdapterResult,
                        >(result.result_json)
                        {
                            Ok(result) => result,
                            Err(error) => {
                                tracing::warn!(
                                    "failed to decode alpha paper shadow result: {error:#}"
                                );
                                continue;
                            }
                        };
                        if let Err(error) = crate::settlement::reconcile_shadow(
                            self.settlement_dispatcher.store_mut(),
                            crate::config::SettlementLane::AlphaPaper,
                            snapshot.generated_at.timestamp_millis(),
                            &settlement.compatibility,
                            &kernel_result.compatibility,
                        ) {
                            tracing::warn!("failed to reconcile alpha paper shadow: {error:#}");
                        }
                    }
                }
                Ok(_) => {}
                Err(error) => tracing::warn!("failed to settle alpha paper sample: {error:#}"),
            }
        }
        let ten_minute_mode = self
            .config
            .settlement
            .mode(crate::config::SettlementLane::TenMinutePricing);
        if ten_minute_mode != crate::config::SettlementLaneMode::Kernel {
            match self
                .ten_minute_pricing
                .observe_agg_trades(&snapshot.snapshot.recent_agg_trades)
            {
                Ok(settlements) if ten_minute_mode == crate::config::SettlementLaneMode::Shadow => {
                    for settlement in settlements {
                        let result = self
                            .settlement_dispatcher
                            .store()
                            .result(&settlement.compatibility.settlement_id);
                        let result = match result {
                            Ok(Some(result)) => result,
                            Ok(None) => {
                                tracing::warn!(
                                    settlement_id = %settlement.compatibility.settlement_id,
                                    "ten-minute shadow result is not available"
                                );
                                continue;
                            }
                            Err(error) => {
                                tracing::warn!(
                                    "failed to load ten-minute shadow result: {error:#}"
                                );
                                continue;
                            }
                        };
                        let kernel_result = serde_json::from_value::<
                            ten_minute_pricing_settlement::TenMinutePricingAdapterResult,
                        >(result.result_json);
                        let kernel_result = match kernel_result {
                            Ok(result) => result,
                            Err(error) => {
                                tracing::warn!(
                                    "failed to decode ten-minute shadow result: {error:#}"
                                );
                                continue;
                            }
                        };
                        if let Err(error) = crate::settlement::reconcile_shadow(
                            self.settlement_dispatcher.store_mut(),
                            crate::config::SettlementLane::TenMinutePricing,
                            snapshot.generated_at.timestamp_millis(),
                            &settlement.compatibility,
                            &kernel_result.compatibility,
                        ) {
                            tracing::warn!("failed to reconcile ten-minute shadow: {error:#}");
                        }
                    }
                }
                Ok(_) => {}
                Err(error) => {
                    tracing::warn!("failed to settle ten-minute pricing sample: {error:#}")
                }
            }
        }
        let poly_two_leg_mode = self
            .config
            .settlement
            .mode(crate::config::SettlementLane::PolyTwoLeg);
        if poly_two_leg_mode != crate::config::SettlementLaneMode::Kernel {
            match self
                .poly_two_leg_samples
                .observe_agg_trades(&snapshot.snapshot.recent_agg_trades, &self.runtime_recorder)
            {
                Ok(settlements)
                    if poly_two_leg_mode == crate::config::SettlementLaneMode::Shadow =>
                {
                    for settlement in settlements {
                        let result = self
                            .settlement_dispatcher
                            .store()
                            .result(&settlement.compatibility.settlement_id);
                        let result = match result {
                            Ok(Some(result)) => result,
                            Ok(None) => {
                                tracing::warn!(
                                    settlement_id = %settlement.compatibility.settlement_id,
                                    "two-leg shadow result is not available"
                                );
                                continue;
                            }
                            Err(error) => {
                                tracing::warn!("failed to load two-leg shadow result: {error:#}");
                                continue;
                            }
                        };
                        let kernel_result = serde_json::from_value::<
                            poly_two_leg_settlement::PolyTwoLegAdapterResult,
                        >(result.result_json);
                        let kernel_result = match kernel_result {
                            Ok(result) => result,
                            Err(error) => {
                                tracing::warn!("failed to decode two-leg shadow result: {error:#}");
                                continue;
                            }
                        };
                        if let Err(error) = crate::settlement::reconcile_shadow(
                            self.settlement_dispatcher.store_mut(),
                            crate::config::SettlementLane::PolyTwoLeg,
                            snapshot.generated_at.timestamp_millis(),
                            &settlement.compatibility,
                            &kernel_result.compatibility,
                        ) {
                            tracing::warn!("failed to reconcile two-leg shadow: {error:#}");
                        }
                    }
                }
                Ok(_) => {}
                Err(error) => {
                    tracing::warn!("failed to settle Polymarket two-leg sample: {error:#}")
                }
            }
        }
        self.alpha_event_tape.observe_snapshot(snapshot);
        let alpha_context_mode = self
            .config
            .settlement
            .mode(crate::config::SettlementLane::AlphaContext);
        if alpha_context_mode != crate::config::SettlementLaneMode::Kernel {
            let settlements = self
                .alpha_context_samples
                .observe_agg_trades(&snapshot.snapshot.recent_agg_trades);
            if alpha_context_mode == crate::config::SettlementLaneMode::Shadow {
                for settlement in settlements {
                    let result = match self
                        .settlement_dispatcher
                        .store()
                        .result(&settlement.compatibility.settlement_id)
                    {
                        Ok(Some(result)) => result,
                        Ok(None) => {
                            tracing::warn!(
                                settlement_id = %settlement.compatibility.settlement_id,
                                "alpha context shadow result is not available"
                            );
                            continue;
                        }
                        Err(error) => {
                            tracing::warn!("failed to load alpha context shadow result: {error:#}");
                            continue;
                        }
                    };
                    let kernel_result = match serde_json::from_value::<
                        alpha_context_settlement::AlphaContextAdapterResult,
                    >(result.result_json)
                    {
                        Ok(result) => result,
                        Err(error) => {
                            tracing::warn!(
                                "failed to decode alpha context shadow result: {error:#}"
                            );
                            continue;
                        }
                    };
                    if let Err(error) = crate::settlement::reconcile_shadow(
                        self.settlement_dispatcher.store_mut(),
                        crate::config::SettlementLane::AlphaContext,
                        snapshot.generated_at.timestamp_millis(),
                        &settlement.compatibility,
                        &kernel_result.compatibility,
                    ) {
                        tracing::warn!("failed to reconcile alpha context shadow: {error:#}");
                    }
                }
            }
        }
        let cross_market_mode = self
            .config
            .settlement
            .mode(crate::config::SettlementLane::CrossMarketProbability);
        if cross_market_mode != crate::config::SettlementLaneMode::Kernel {
            let xpa_settlements = self
                .cross_market_probability
                .observe_agg_trades(&snapshot.snapshot.recent_agg_trades);
            for settlement in xpa_settlements {
                if cross_market_mode == crate::config::SettlementLaneMode::Shadow {
                    match self
                        .settlement_dispatcher
                        .store()
                        .result(&settlement.compatibility.settlement_id)
                    {
                        Ok(Some(result)) => {
                            match serde_json::from_value::<
                                cross_market_probability_settlement::CrossMarketProbabilityAdapterResult,
                            >(result.result_json)
                            {
                                Ok(kernel_result) => {
                                    if let Err(error) = crate::settlement::reconcile_shadow(
                                        self.settlement_dispatcher.store_mut(),
                                        crate::config::SettlementLane::CrossMarketProbability,
                                        snapshot.generated_at.timestamp_millis(),
                                        &settlement.compatibility,
                                        &kernel_result.compatibility,
                                    ) {
                                        tracing::warn!(
                                            "failed to reconcile XPA-10M shadow: {error:#}"
                                        );
                                    }
                                }
                                Err(error) => tracing::warn!(
                                    "failed to decode XPA-10M shadow result: {error:#}"
                                ),
                            }
                        }
                        Ok(None) => tracing::warn!(
                            settlement_id = %settlement.compatibility.settlement_id,
                            "XPA-10M shadow result is not available"
                        ),
                        Err(error) => {
                            tracing::warn!("failed to load XPA-10M shadow result: {error:#}")
                        }
                    }
                }
                if self.quiet_startup {
                    println!(
                        "{}",
                        display::style_terminal_pulse(
                            &settlement.notification,
                            display::terminal_effects_enabled()
                        )
                    );
                }
            }
        }
        let sample_refs = self
            .microstructure_sample_collector
            .observe_snapshot_with_kernel(snapshot, &mut self.settlement_kernel);
        if self
            .config
            .settlement
            .mode(crate::config::SettlementLane::Microstructure)
            == crate::config::SettlementLaneMode::Shadow
        {
            for legacy in self
                .microstructure_sample_collector
                .take_shadow_settlements()
            {
                let result = match self
                    .settlement_dispatcher
                    .store()
                    .result(&legacy.settlement_id)
                {
                    Ok(Some(result)) => result,
                    Ok(None) => {
                        tracing::warn!(
                            settlement_id = %legacy.settlement_id,
                            "microstructure shadow result is not available"
                        );
                        continue;
                    }
                    Err(error) => {
                        tracing::warn!("failed to load microstructure shadow result: {error:#}");
                        continue;
                    }
                };
                let kernel_result = match serde_json::from_value::<
                    microstructure_settlement::MicrostructureAdapterResult,
                >(result.result_json)
                {
                    Ok(result) => result,
                    Err(error) => {
                        tracing::warn!("failed to decode microstructure shadow result: {error:#}");
                        continue;
                    }
                };
                if let Err(error) = crate::settlement::reconcile_shadow(
                    self.settlement_dispatcher.store_mut(),
                    crate::config::SettlementLane::Microstructure,
                    snapshot.generated_at.timestamp_millis(),
                    &legacy,
                    &kernel_result.compatibility,
                ) {
                    tracing::warn!("failed to reconcile microstructure shadow: {error:#}");
                }
            }
        }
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
        .map(|lane| {
            format!("{}={:?}", lane.as_str(), app.config.settlement.mode(lane)).to_lowercase()
        })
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
    let modes = crate::config::SettlementLane::ALL
        .into_iter()
        .map(|lane| app.config.settlement.mode(lane))
        .collect::<Vec<_>>();
    let lane_mode = modes
        .first()
        .filter(|mode| modes.iter().all(|candidate| candidate == *mode))
        .map(|mode| format!("{mode:?}").to_uppercase())
        .unwrap_or_else(|| "MIXED".to_string());
    Ok(format!(
        "[SETTLEMENT] {}/{} · pending {} · overdue {} · retry {} · lanes {}",
        diagnostics.journal_mode.to_uppercase(),
        diagnostics.quick_check.to_uppercase(),
        health.pending,
        health.overdue,
        health.retryable_error,
        lane_mode,
    ))
}

fn format_quiet_startup_summary(app: &App) -> String {
    let live_count = app.config.alpha.live.len();
    let paper_count = app.config.alpha.paper.len();
    let research_count = app.config.alpha.research.len();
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

#[cfg(test)]
#[allow(dead_code)]
fn apply_candidate_liquidity_snapshot_to_decision(
    config: &Config,
    live_window: &LiveWindowState,
    decision: &mut MarketDecision,
    health: DataHealth,
    liquidity_snapshot: crate::liquidity::service::contracts::LiquidityApiSnapshotV1,
) -> bool {
    if health == DataHealth::Stale || !decision.grade.shows_key_levels() {
        return false;
    }

    let mut context = evaluate_market_structure(
        config,
        &decision.features,
        &liquidity_snapshot,
        live_window,
        health,
        decision.direction,
    );
    if context.trigger_level.is_none() {
        return false;
    }

    context.safety_buffer_grade = crate::market_structure::SafetyBufferGrade::C;
    context.execution_allowed = false;
    if !context.liquidity_reason.contains("候选位置") {
        context.liquidity_reason = format!(
            "候选位置：{}；当前盘口未达执行级新鲜确认，只生成计划，禁止开仓",
            context.liquidity_reason
        );
    }
    if health != DataHealth::Ready && !context.liquidity_reason.contains("策略数据未就绪") {
        context.liquidity_reason = format!(
            "候选位置：策略数据未就绪；{}；只生成参考位置，禁止开仓",
            context.liquidity_reason.trim_start_matches("候选位置：")
        );
    }

    decision.advice = MarketAdvice::NoTrade;
    if matches!(decision.severity, AlertSeverity::Info) {
        decision.severity = AlertSeverity::Warning;
    }
    decision
        .reasons
        .retain(|reason| !reason.contains("高可信盘口未就绪"));
    decision
        .reasons
        .retain(|reason| !is_strategy_data_wait_reason(reason));
    let reason = if health == DataHealth::Ready {
        "高可信执行确认未就绪，候选位置已生成；等待 HIGH + execution-grade 再允许开仓"
    } else {
        "策略数据未就绪，候选位置已生成；等待策略数据 Ready 后再允许开仓"
    }
    .to_string();
    if !decision.reasons.iter().any(|existing| existing == &reason) {
        decision.reasons.push(reason);
    }
    append_missing_data_reason(config, health, decision, Some(&liquidity_snapshot));
    decision.market_structure_context = Some(context);
    decision.liquidity_context = Some(liquidity_snapshot);
    true
}

#[cfg(test)]
#[allow(dead_code)]
fn enforce_grade_and_kline_execution_gates(
    decision: &mut MarketDecision,
    context: &mut crate::market_structure::MarketStructureContext,
) {
    if decision.grade == crate::types::MarketGrade::B {
        context.execution_allowed = false;
        if !context.liquidity_reason.contains("B级仅候选") {
            context
                .liquidity_reason
                .push_str("；B级仅候选，A-以上才允许执行");
        }
        let reason = "B级仅候选，A-以上才允许执行".to_string();
        if !decision.reasons.iter().any(|existing| existing == &reason) {
            decision.reasons.push(reason);
        }
        return;
    }

    if !decision.grade.is_a_tier() {
        return;
    }

    if market_structure_conflicts_with_35k(decision, context.setup_type) {
        context.execution_allowed = false;
        if !context.liquidity_reason.contains("35K结构冲突") {
            context.liquidity_reason.push_str("；35K结构冲突，禁止执行");
        }
        let reason = "35K结构冲突，禁止执行".to_string();
        if !decision.reasons.iter().any(|existing| existing == &reason) {
            decision.reasons.push(reason);
        }
        return;
    }
}

#[cfg(test)]
#[allow(dead_code)]
fn market_structure_conflicts_with_35k(
    decision: &MarketDecision,
    setup_type: crate::market_structure::SetupType,
) -> bool {
    use crate::market_structure::SetupType;
    use crate::types::{KlineStructureBias, MarketDirection};

    let structure_direction = match setup_type {
        SetupType::BreakoutRetestLong | SetupType::LowerSweepFailureLong => MarketDirection::Long,
        SetupType::BreakdownRetestShort | SetupType::UpperSweepFailureShort => {
            MarketDirection::Short
        }
        SetupType::None => MarketDirection::Range,
    };
    if structure_direction == MarketDirection::Range || !decision.features.kline_structure.ready {
        return false;
    }

    matches!(
        (decision.features.kline_structure.bias, structure_direction),
        (KlineStructureBias::Long, MarketDirection::Short)
            | (KlineStructureBias::Short, MarketDirection::Long)
    )
}

#[cfg(test)]
#[allow(dead_code)]
fn append_missing_data_reason(
    config: &Config,
    health: DataHealth,
    decision: &mut MarketDecision,
    snapshot: Option<&crate::liquidity::service::contracts::LiquidityApiSnapshotV1>,
) {
    let mut gaps = Vec::new();
    match health {
        DataHealth::Ready => {}
        DataHealth::WarmingUp => gaps.push("策略K线/现货确认预热".to_string()),
        DataHealth::Degraded => gaps.push("策略行情连接降级/重连中".to_string()),
        DataHealth::Stale => gaps.push("策略行情过期".to_string()),
    }

    let Some(snapshot) = snapshot else {
        gaps.push("盘口快照缺失".to_string());
        push_missing_data_reason(decision, gaps);
        return;
    };

    let missing_feeds = missing_liquidity_feeds(config, Some(snapshot));
    if !missing_feeds.is_empty() {
        gaps.push("策略缺盘口数据".to_string());
        gaps.push(format!("盘口缺{}", display_feed_list(&missing_feeds)));
    }
    if snapshot.snapshot.data_confidence != DataConfidence::High {
        gaps.push(format!(
            "盘口可信度={:?}",
            snapshot.snapshot.data_confidence
        ));
    }
    if snapshot.snapshot.orderbook_status != OrderBookStatus::Ready {
        gaps.push(format!(
            "订单簿状态={:?}",
            snapshot.snapshot.orderbook_status
        ));
    }
    if let Some(value) = snapshot.snapshot.latency.max_total_latency_ms {
        if value > config.liquidity.max_signal_latency_ms {
            gaps.push(format!(
                "盘口总延迟={}ms>{}ms",
                value, config.liquidity.max_signal_latency_ms
            ));
        }
    } else {
        gaps.push("盘口总延迟缺失".to_string());
    }
    if let Some(value) = snapshot.snapshot.latency.max_orderbook_age_ms {
        if value > config.liquidity.max_orderbook_age_ms {
            gaps.push(format!(
                "订单簿age={}ms>{}ms",
                value, config.liquidity.max_orderbook_age_ms
            ));
        }
    } else {
        gaps.push("订单簿age缺失".to_string());
    }

    push_missing_data_reason(decision, gaps);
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

#[cfg(test)]
#[allow(dead_code)]
fn push_missing_data_reason(decision: &mut MarketDecision, mut gaps: Vec<String>) {
    gaps.sort();
    gaps.dedup();
    if gaps.is_empty() {
        return;
    }
    decision
        .reasons
        .retain(|reason| !reason.starts_with("缺失数据："));
    decision
        .reasons
        .push(format!("缺失数据：{}", gaps.join("；")));
}

#[cfg(test)]
#[allow(dead_code)]
fn display_feed_list(feeds: &[String]) -> String {
    feeds
        .iter()
        .map(|feed| match feed.as_str() {
            "depth" => "depth",
            "agg_trade" => "aggTrade",
            "book_ticker" => "bookTicker",
            other => other,
        })
        .collect::<Vec<_>>()
        .join("/")
}

#[cfg(test)]
#[allow(dead_code)]
fn liquidity_snapshot_can_feed_strategy(
    data_confidence: DataConfidence,
    orderbook_status: OrderBookStatus,
    is_execution_grade: bool,
    health: DataHealth,
) -> bool {
    data_confidence == DataConfidence::High
        && orderbook_status == OrderBookStatus::Ready
        && is_execution_grade
        && health == DataHealth::Ready
}

fn concise_error(err: &anyhow::Error) -> String {
    let mut messages = err
        .chain()
        .map(|cause| sanitize_error_message(&cause.to_string()))
        .filter(|message| !message.is_empty())
        .collect::<Vec<_>>();
    messages.dedup();
    messages.join(": ")
}

fn sanitize_error_message(message: &str) -> String {
    message
        .split("https://")
        .next()
        .unwrap_or(message)
        .trim()
        .trim_end_matches(':')
        .trim()
        .to_string()
}

#[cfg(test)]
mod tests;
