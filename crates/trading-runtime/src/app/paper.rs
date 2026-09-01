use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use tracing::{debug, warn};

use super::{
    App,
    display::{
        cn_direction, format_estimated_liquidation_map_compact, format_liquidation_flow_compact,
        format_local_time, format_volume_profiles_compact, optional_i64_label,
    },
    logging::{env_flag_enabled, join_text, to_json_string},
    paper_registration::{alpha_paper_registration_blockers, alpha_startup_warmup_blockers},
};
use crate::{
    alpha::{
        AlphaDecision, AlphaExpectancyGrade, AlphaTriggerKey, aligned_window_end_ms,
        aligned_window_start_ms, alpha_trigger_id, alpha_window_event_id,
        select_best_alpha_decision_with_wall_v2,
    },
    config::AlphaRuleStage,
    event_contract::{
        EventContractPayoff, EventOutcome, SETTLEMENT_HORIZON_MINUTES, SETTLEMENT_PRICE_PROTOCOL,
        directional_outcome,
    },
    types::{DataHealth, MarketDecision, MarketDirection},
};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(super) struct PendingAlphaPaperSettlement {
    pub(super) signal_id: String,
    #[serde(default = "legacy_settlement_price_protocol")]
    pub(super) settlement_price_protocol: String,
    pub(super) signal_ts: i64,
    pub(super) settle_due_ts: i64,
    pub(super) alpha_label: String,
    pub(super) direction: MarketDirection,
    pub(super) grade: AlphaExpectancyGrade,
    pub(super) score: u32,
    pub(super) expectancy_r: f64,
    pub(super) win_rate: f64,
    #[serde(default = "legacy_expectancy_source")]
    pub(super) expectancy_source: String,
    pub(super) entry_price: f64,
    #[serde(default)]
    pub(super) entry_price_source: String,
    #[serde(default)]
    pub(super) best_price: f64,
    #[serde(default)]
    pub(super) worst_price: f64,
    #[serde(default)]
    pub(super) best_price_ts: Option<i64>,
    #[serde(default)]
    pub(super) worst_price_ts: Option<i64>,
    pub(super) scan_minute: u32,
    pub(super) kline_ts: i64,
    pub(super) liquidity_generated_at: Option<DateTime<Utc>>,
    pub(super) liquidity_age_ms_at_signal: Option<i64>,
    pub(super) period: String,
    pub(super) entry_reason: String,
    pub(super) decision_reasons: String,
    pub(super) signal_reasons: String,
    pub(super) alpha_blockers: String,
    pub(super) liquidity_confirmed: bool,
    pub(super) liquidity_blockers: String,
    pub(super) data_health: String,
    #[serde(default)]
    pub(super) market_regime_label: String,
    #[serde(default)]
    pub(super) market_regime_confidence: u32,
    #[serde(default)]
    pub(super) market_regime_direction: String,
    pub(super) kline_structure: String,
    pub(super) kline_quality_score: u32,
    pub(super) kline_position_in_range: Option<f64>,
    pub(super) supertrend_1m: String,
    pub(super) supertrend_5m: String,
    pub(super) pullback_summary: String,
    pub(super) liquidity_summary: String,
    pub(super) feature_snapshot_json: String,
    pub(super) alpha_candidates_json: String,
    pub(super) liquidity_snapshot_json: String,
}

#[derive(Debug, Clone, PartialEq)]
pub(super) struct AlphaPaperOutcome {
    pub(super) label: &'static str,
    pub(super) win: bool,
    pub(super) return_bps: f64,
    pub(super) event_result_r: f64,
}

pub(super) fn alpha_paper_outcome(
    direction: MarketDirection,
    entry_price: f64,
    settle_price: f64,
) -> AlphaPaperOutcome {
    let raw_return = if entry_price.abs() <= f64::EPSILON {
        0.0
    } else {
        settle_price / entry_price - 1.0
    };
    let directional_return = match direction {
        MarketDirection::Long => raw_return,
        MarketDirection::Short => -raw_return,
        MarketDirection::Range => 0.0,
    };
    let return_bps = directional_return * 10_000.0;
    match directional_outcome(direction, entry_price, settle_price) {
        EventOutcome::Win => AlphaPaperOutcome {
            label: "WIN",
            win: true,
            return_bps,
            event_result_r: EventContractPayoff::standard().realized_r(EventOutcome::Win),
        },
        EventOutcome::Loss => AlphaPaperOutcome {
            label: "LOSS",
            win: false,
            return_bps,
            event_result_r: EventContractPayoff::standard().realized_r(EventOutcome::Loss),
        },
        EventOutcome::Flat => AlphaPaperOutcome {
            label: "FLAT",
            win: false,
            return_bps,
            event_result_r: EventContractPayoff::standard().realized_r(EventOutcome::Flat),
        },
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct AlphaPaperExcursion {
    pub(super) mfe_bps: f64,
    pub(super) mae_bps: f64,
    pub(super) time_to_mfe_sec: Option<i64>,
    pub(super) time_to_mae_sec: Option<i64>,
}

pub(super) fn update_alpha_paper_excursion(
    sample: &mut PendingAlphaPaperSettlement,
    price: f64,
    ts_ms: i64,
) {
    if price <= 0.0 {
        return;
    }
    if sample.best_price <= 0.0 {
        sample.best_price = sample.entry_price;
    }
    if sample.worst_price <= 0.0 {
        sample.worst_price = sample.entry_price;
    }
    if sample.best_price_ts.is_none() {
        sample.best_price_ts = Some(sample.signal_ts);
    }
    if sample.worst_price_ts.is_none() {
        sample.worst_price_ts = Some(sample.signal_ts);
    }

    match sample.direction {
        MarketDirection::Long => {
            if price > sample.best_price {
                sample.best_price = price;
                sample.best_price_ts = Some(ts_ms);
            }
            if price < sample.worst_price {
                sample.worst_price = price;
                sample.worst_price_ts = Some(ts_ms);
            }
        }
        MarketDirection::Short => {
            if price < sample.best_price {
                sample.best_price = price;
                sample.best_price_ts = Some(ts_ms);
            }
            if price > sample.worst_price {
                sample.worst_price = price;
                sample.worst_price_ts = Some(ts_ms);
            }
        }
        MarketDirection::Range => {}
    }
}

pub(super) fn alpha_paper_excursion(sample: &PendingAlphaPaperSettlement) -> AlphaPaperExcursion {
    let mfe_bps = alpha_paper_directional_return_bps(
        sample.direction,
        sample.entry_price,
        sample.best_price.max(f64::EPSILON),
    )
    .max(0.0);
    let mae_bps = alpha_paper_directional_return_bps(
        sample.direction,
        sample.entry_price,
        sample.worst_price.max(f64::EPSILON),
    )
    .min(0.0);
    AlphaPaperExcursion {
        mfe_bps,
        mae_bps,
        time_to_mfe_sec: sample
            .best_price_ts
            .map(|ts| (ts - sample.signal_ts).max(0) / 1_000),
        time_to_mae_sec: sample
            .worst_price_ts
            .map(|ts| (ts - sample.signal_ts).max(0) / 1_000),
    }
}

fn alpha_paper_directional_return_bps(
    direction: MarketDirection,
    entry_price: f64,
    price: f64,
) -> f64 {
    if entry_price.abs() <= f64::EPSILON {
        return 0.0;
    }
    let raw_return = price / entry_price - 1.0;
    let directional_return = match direction {
        MarketDirection::Long => raw_return,
        MarketDirection::Short => -raw_return,
        MarketDirection::Range => 0.0,
    };
    directional_return * 10_000.0
}

pub(super) fn classify_alpha_paper_loss(
    outcome: &AlphaPaperOutcome,
    sample: &PendingAlphaPaperSettlement,
    mfe_bps: f64,
    mae_bps: f64,
) -> String {
    crate::risk_report::classify_paper_loss(
        outcome.label,
        outcome.return_bps,
        mfe_bps,
        mae_bps,
        sample.kline_position_in_range,
        &sample.data_health,
        &sample.liquidity_blockers,
        &sample.liquidity_summary,
    )
}

pub(super) fn format_alpha_paper_terminal_settlement(
    alpha: &str,
    direction: &str,
    outcome: &str,
    entry_price: f64,
    settle_price: f64,
    return_bps: f64,
    mfe_bps: f64,
    mae_bps: f64,
    loss_category: &str,
    wins: usize,
    settled: usize,
    win_rate: f64,
    settle_time: &str,
) -> String {
    let header = match outcome.to_ascii_uppercase().as_str() {
        "WIN" => "[结算WIN][纸盘]",
        "LOSS" => "[结算LOSS][纸盘]",
        _ => "[观察结算][纸盘]",
    };
    let loss = if loss_category == "-" {
        String::new()
    } else {
        format!(" | 分类={loss_category}")
    };
    format!(
        "{header} {settle_time} | {alpha} {direction} | {outcome} | 入场={entry_price:.2} | 结算={settle_price:.2} | 收益={return_bps:+.1}bps | MFE={mfe_bps:+.1}bps | MAE={mae_bps:+.1}bps{loss} | 累计={wins}/{settled} | 胜率={:.1}%",
        win_rate * 100.0
    )
}

impl App {
    pub(super) fn register_configured_alpha_paper_samples(
        &mut self,
        decision: &MarketDecision,
        alpha_health: DataHealth,
        strategy_blockers: &[String],
    ) {
        let live_alpha_selected = decision.alpha_decision.as_ref().is_some_and(|alpha| {
            self.config.alpha.stage_for_rule_id(alpha.signal.rule_id) == Some(AlphaRuleStage::Live)
                && decision.alpha_triggered_now.iter().any(|trigger| {
                    trigger.rule_id == alpha.signal.rule_id
                        && trigger.direction == alpha.signal.direction
                })
        });
        if live_alpha_selected && self.register_alpha_paper_sample(decision) {
            self.alpha_event_tape.on_alpha_signal(decision);
        }

        let Some(snapshot) = decision.liquidity_context.as_ref() else {
            return;
        };
        let snapshot_price = snapshot.snapshot.liquidity_map.current_price;
        let current_price = if snapshot_price > 0.0 {
            snapshot_price
        } else {
            self.live_window.current_price
        };
        let triggered_paper_candidates = decision
            .alpha_triggered_now
            .iter()
            .filter(|trigger| trigger.stage == AlphaRuleStage::Paper)
            .filter_map(|trigger| {
                decision.alpha_candidates.iter().find(|candidate| {
                    candidate.rule_id == trigger.rule_id
                        && candidate.direction == trigger.direction
                        && candidate.matched
                })
            })
            .cloned()
            .collect::<Vec<_>>();
        for candidate in triggered_paper_candidates {
            let Some(paper_alpha) = select_best_alpha_decision_with_wall_v2(
                std::slice::from_ref(&candidate),
                snapshot,
                self.latest_wall_v2_snapshot.as_ref(),
                current_price,
                alpha_health == DataHealth::Ready,
                strategy_blockers,
            ) else {
                continue;
            };
            let mut paper_decision = decision.clone();
            paper_decision.alpha_decision = Some(paper_alpha);
            if self.register_alpha_paper_sample(&paper_decision) {
                self.alpha_event_tape.on_alpha_signal(&paper_decision);
            }
        }
    }

    pub(super) fn register_alpha_paper_sample(&mut self, decision: &MarketDecision) -> bool {
        let Some(alpha) = decision.alpha_decision.as_ref() else {
            return false;
        };
        if alpha.signal.rule_id.is_retired() {
            debug!("skip retired Alpha rule {}", alpha.signal.rule_id);
            return false;
        }
        let event_trigger = decision.alpha_window_event.as_ref().and_then(|event| {
            event.triggers.get(&AlphaTriggerKey::new(
                alpha.signal.rule_id,
                alpha.signal.direction,
            ))
        });
        let entry_price = event_trigger
            .map(|trigger| trigger.entry_price)
            .or_else(|| {
                decision
                    .liquidity_context
                    .as_ref()
                    .map(|snapshot| snapshot.snapshot.liquidity_map.current_price)
                    .filter(|price| *price > 0.0)
            })
            .unwrap_or(self.live_window.current_price);
        if entry_price <= 0.0 {
            warn!("skip alpha paper sample because entry price is invalid: {entry_price}");
            return false;
        }
        let mut registration_blockers = alpha_startup_warmup_blockers(
            &self.config,
            self.alpha_registration_ready_since,
            Utc::now(),
        );
        registration_blockers.extend(alpha_paper_registration_blockers(
            decision,
            &self.live_window,
        ));
        if !registration_blockers.is_empty() {
            let blockers = registration_blockers.join("；");
            debug!(
                "skip alpha paper sample {} because registration gate failed: {blockers}",
                alpha.signal.rule_label
            );
            return false;
        }

        let snapshot_signal_ts = decision
            .liquidity_context
            .as_ref()
            .map(|snapshot| snapshot.generated_at.timestamp_millis())
            .unwrap_or_else(|| self.live_window.price_last_update.timestamp_millis());
        let signal_ts = event_trigger
            .map(|trigger| trigger.triggered_at_ms)
            .unwrap_or(snapshot_signal_ts);
        let entry_price_source = decision
            .liquidity_context
            .as_ref()
            .map(|snapshot| format!("{:?}", snapshot.snapshot.liquidity_map.current_price_source))
            .unwrap_or_else(|| format!("{:?}", self.live_window.price_source));
        let window_start_ms = decision
            .alpha_window_event
            .as_ref()
            .map(|event| event.window_start_ms)
            .unwrap_or_else(|| aligned_window_start_ms(signal_ts));
        let event_id = decision
            .alpha_window_event
            .as_ref()
            .map(|event| event.event_id.clone())
            .unwrap_or_else(|| alpha_window_event_id(&self.config.futures_pair, window_start_ms));
        let signal_id = event_trigger
            .map(|trigger| trigger.trigger_id.clone())
            .unwrap_or_else(|| {
                alpha_trigger_id(&event_id, alpha.signal.rule_id, alpha.signal.direction)
            });
        let settle_due_ts = decision
            .alpha_window_event
            .as_ref()
            .map(|event| event.window_end_ms)
            .unwrap_or_else(|| aligned_window_end_ms(signal_ts));
        let already_registered = self
            .alpha_paper_kernel_registrations
            .iter()
            .any(|sample| sample.signal_id == signal_id);
        if already_registered {
            return false;
        }
        let liquidity_generated_at = decision
            .liquidity_context
            .as_ref()
            .map(|snapshot| snapshot.generated_at);
        let liquidity_age_ms_at_signal = liquidity_generated_at
            .map(|generated_at| (Utc::now() - generated_at).num_milliseconds().max(0));
        let liquidity_confirmed = alpha
            .liquidity
            .as_ref()
            .map(|liquidity| liquidity.confirmed)
            .unwrap_or(false);
        let liquidity_blockers = alpha
            .liquidity
            .as_ref()
            .map(|liquidity| join_text(&liquidity.blockers))
            .unwrap_or_default();
        let decision_reasons = join_text(&decision.reasons);
        let signal_reasons = join_text(&alpha.signal.reasons);
        let alpha_blockers = join_text(&alpha.blockers);
        let entry_reason = alpha_entry_reason(alpha, &decision_reasons, &liquidity_blockers);
        let features = &decision.features;
        let liquidity_summary = decision
            .liquidity_context
            .as_ref()
            .map(format_alpha_paper_liquidity_summary)
            .unwrap_or_else(|| "no_liquidity_snapshot".to_string());
        let compact_csv = env_flag_enabled("ALPHA_PAPER_COMPACT_CSV");
        let liquidity_snapshot_json = if compact_csv {
            String::new()
        } else {
            decision
                .liquidity_context
                .as_ref()
                .map(to_json_string)
                .unwrap_or_default()
        };
        let pending = PendingAlphaPaperSettlement {
            signal_id,
            settlement_price_protocol: SETTLEMENT_PRICE_PROTOCOL.to_string(),
            signal_ts,
            settle_due_ts,
            alpha_label: alpha.signal.rule_label.clone(),
            direction: alpha.signal.direction,
            grade: alpha.signal.expectancy_grade,
            score: alpha.signal.score,
            expectancy_r: alpha.signal.expectancy_r,
            win_rate: alpha.signal.win_rate,
            expectancy_source: crate::alpha::metadata::REFERENCE_EXPECTANCY_SOURCE.to_string(),
            entry_price,
            entry_price_source,
            best_price: entry_price,
            worst_price: entry_price,
            best_price_ts: Some(signal_ts),
            worst_price_ts: Some(signal_ts),
            scan_minute: decision.scan_minute,
            kline_ts: decision.features.ts,
            liquidity_generated_at,
            liquidity_age_ms_at_signal,
            period: "10m".to_string(),
            entry_reason,
            decision_reasons,
            signal_reasons,
            alpha_blockers,
            liquidity_confirmed,
            liquidity_blockers,
            data_health: format!("{:?}", decision.data_health),
            market_regime_label: features.market_regime.label_cn().to_string(),
            market_regime_confidence: features.market_regime.confidence,
            market_regime_direction: cn_direction(features.market_regime.direction).to_string(),
            kline_structure: format!(
                "{:?}:{:?}",
                features.kline_structure.bias, features.kline_structure.setup
            ),
            kline_quality_score: features.kline_structure.quality_score,
            kline_position_in_range: features.kline_structure.position_in_range,
            supertrend_1m: format_supertrend_summary(&features.supertrend_1m),
            supertrend_5m: format_supertrend_summary(&features.supertrend_5m),
            pullback_summary: format_pullback_summary(&features.pullback),
            liquidity_summary,
            feature_snapshot_json: if compact_csv {
                String::new()
            } else {
                to_json_string(features)
            },
            alpha_candidates_json: if compact_csv {
                String::new()
            } else {
                to_json_string(&decision.alpha_candidates)
            },
            liquidity_snapshot_json,
        };
        let draft = match super::paper_settlement::task_draft(
            &pending,
            self.config.microstructure_samples.max_markout_lag_ms.max(0),
        ) {
            Ok(draft) => draft,
            Err(error) => {
                warn!("failed to build alpha paper settlement task: {error:#}");
                return false;
            }
        };
        if let Err(error) = self.settlement_kernel.register(&draft, signal_ts) {
            warn!("failed to register alpha paper settlement task: {error:#}");
            return false;
        }
        self.alpha_paper_kernel_registrations.push(pending);
        if self.quiet_startup {
            println!(
                "[纸面登记] {} {} | 入场={:.2} | 结算={}分钟后 | CSV={}",
                alpha.signal.rule_label,
                cn_direction(alpha.signal.direction),
                entry_price,
                SETTLEMENT_HORIZON_MINUTES,
                self.config.alert.alpha_paper_settlement_csv_path
            );
        }
        true
    }
}

fn legacy_expectancy_source() -> String {
    crate::alpha::metadata::LEGACY_EXPECTANCY_SOURCE.to_string()
}

fn legacy_settlement_price_protocol() -> String {
    "legacy".to_string()
}

fn alpha_entry_reason(
    alpha: &AlphaDecision,
    decision_reasons: &str,
    liquidity_blockers: &str,
) -> String {
    let mut parts = vec![
        format!("strategy={}", alpha.signal.rule_label),
        format!("direction={}", cn_direction(alpha.signal.direction)),
        format!("expectancy={:+.3}R", alpha.signal.expectancy_r),
        format!("win_rate={:.1}%", alpha.signal.win_rate * 100.0),
    ];
    if !alpha.signal.reasons.is_empty() {
        parts.push(format!(
            "signal_reasons={}",
            join_text(&alpha.signal.reasons)
        ));
    }
    if let Some(liquidity) = alpha.liquidity.as_ref() {
        parts.push(format!(
            "liquidity_score={}; liquidity_confirmed={}",
            liquidity.score, liquidity.confirmed
        ));
        if !liquidity.notes.is_empty() {
            parts.push(format!("liquidity_notes={}", join_text(&liquidity.notes)));
        }
    }
    if decision_reasons != "-" {
        parts.push(format!("decision_reasons={decision_reasons}"));
    }
    if liquidity_blockers != "-" {
        parts.push(format!("liquidity_blockers={liquidity_blockers}"));
    }
    parts.join("; ")
}

fn format_supertrend_summary(snapshot: &crate::types::SupertrendSnapshot) -> String {
    format!(
        "{:?} ready={} line={} dist_bps={} flip_age={}",
        snapshot.direction,
        snapshot.ready,
        optional_f64_label(snapshot.line),
        optional_f64_label(snapshot.distance_bps),
        snapshot
            .flip_age
            .map(|age| age.to_string())
            .unwrap_or_else(|| "-".to_string())
    )
}

fn format_pullback_summary(snapshot: &crate::types::PullbackSnapshot) -> String {
    format!(
        "ready={} ema_stack={:?} depth_bps={} touchEMA25={} touchST={} reclaimEMA7={} confirmBars={}",
        snapshot.ready,
        snapshot.ema_stack_direction,
        optional_f64_label(snapshot.depth_bps),
        snapshot.touched_ema25,
        snapshot.touched_supertrend,
        snapshot.reclaimed_ema7,
        snapshot.confirmation_bars_after_touch
    )
}

fn optional_f64_label(value: Option<f64>) -> String {
    value
        .map(|value| format!("{value:.4}"))
        .unwrap_or_else(|| "-".to_string())
}

fn format_alpha_paper_liquidity_summary(
    snapshot: &crate::liquidity::service::contracts::LiquidityApiSnapshotV1,
) -> String {
    let payload = &snapshot.snapshot;
    let monitor = payload
        .liquidity_map
        .monitor
        .as_ref()
        .or(payload.monitor.as_ref());
    let cvd = monitor
        .and_then(|monitor| monitor.trade_flow.as_ref())
        .map(|flow| format!("{:?}", flow.cvd_trend))
        .unwrap_or_else(|| "-".to_string());
    let depth = monitor
        .map(|monitor| format!("{:?}", monitor.depth_pressure))
        .unwrap_or_else(|| "-".to_string());
    let liquidation = monitor
        .and_then(|monitor| monitor.liquidation_flow.as_ref())
        .map(format_liquidation_flow_compact)
        .unwrap_or_else(|| "-".to_string());
    let volume_profile = monitor
        .map(format_volume_profiles_compact)
        .unwrap_or_else(|| "-".to_string());
    let estimated_liquidation_map = monitor
        .and_then(|monitor| monitor.estimated_liquidation_map.as_ref())
        .map(format_estimated_liquidation_map_compact)
        .unwrap_or_else(|| "未来清算估算=未就绪".to_string());
    format!(
        "generated_at={} price={:.2} conf={:?} exec={} latency_exec={} cvd={} depth={} liquidation={} estimated_liquidation={} vp={} max_latency_ms={} orderbook_age_ms={}",
        format_local_time(snapshot.generated_at),
        payload.liquidity_map.current_price,
        payload.data_confidence,
        payload.is_execution_grade,
        payload.latency.is_execution_grade,
        cvd,
        depth,
        liquidation,
        estimated_liquidation_map,
        volume_profile,
        optional_i64_label(payload.latency.max_total_latency_ms),
        optional_i64_label(payload.latency.max_orderbook_age_ms)
    )
}
