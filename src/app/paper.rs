use std::path::PathBuf;

use chrono::{DateTime, Utc};
use tracing::{debug, warn};

use super::{
    App,
    display::{
        cn_direction, format_estimated_liquidation_map_compact, format_liquidation_flow_compact,
        format_local_time, format_local_time_ms, format_volume_profiles_compact,
        optional_i64_label,
    },
    logging::{env_flag_enabled, join_text, to_json_string},
    paper_csv::{AlphaPaperSettlementCsvRow, append_alpha_paper_settlement_csv},
    paper_registration::alpha_paper_registration_blockers,
};
use crate::{
    alpha::{AlphaDecision, AlphaExpectancyGrade, select_best_alpha_decision_for_stage},
    config::AlphaRuleStage,
    types::{DataHealth, MarketDecision, MarketDirection},
};

#[derive(Debug, Clone)]
pub(super) struct PendingAlphaPaperSettlement {
    pub(super) signal_id: String,
    pub(super) signal_ts: i64,
    pub(super) settle_due_ts: i64,
    pub(super) alpha_label: String,
    pub(super) direction: MarketDirection,
    pub(super) grade: AlphaExpectancyGrade,
    pub(super) score: u32,
    pub(super) expectancy_r: f64,
    pub(super) win_rate: f64,
    pub(super) risk_bps: f64,
    pub(super) payout_r: f64,
    pub(super) max_hold_minutes: usize,
    pub(super) entry_price: f64,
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
    if return_bps > 0.0 {
        AlphaPaperOutcome {
            label: "WIN",
            win: true,
            return_bps,
        }
    } else if return_bps < 0.0 {
        AlphaPaperOutcome {
            label: "LOSS",
            win: false,
            return_bps,
        }
    } else {
        AlphaPaperOutcome {
            label: "FLAT",
            win: false,
            return_bps,
        }
    }
}

pub(super) fn format_alpha_paper_terminal_summary(
    wins: usize,
    settled: usize,
    win_rate: f64,
    latest_settle_time: &str,
) -> String {
    format!(
        "[纸面结算] 最新={latest_settle_time} | 累计={wins}/{settled} | 胜率={:.1}%",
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
        let Some(paper_alpha) = select_best_alpha_decision_for_stage(
            &self.config,
            AlphaRuleStage::Paper,
            &decision.alpha_candidates,
            snapshot,
            current_price,
            alpha_health == DataHealth::Ready,
            strategy_blockers,
        ) else {
            return;
        };
        let mut paper_decision = decision.clone();
        paper_decision.alpha_decision = Some(paper_alpha);
        if self.register_alpha_paper_sample(&paper_decision) {
            self.alpha_event_tape.on_alpha_signal(&paper_decision);
        }
    }

    pub(super) fn register_alpha_paper_sample(&mut self, decision: &MarketDecision) -> bool {
        let Some(alpha) = decision.alpha_decision.as_ref() else {
            return false;
        };
        let entry_price = alpha
            .plan
            .as_ref()
            .map(|plan| plan.entry_price)
            .unwrap_or(self.live_window.current_price);
        if entry_price <= 0.0 {
            warn!("skip alpha paper sample because entry price is invalid: {entry_price}");
            return false;
        }
        if let Some(active_sample) = self.pending_alpha_paper_settlements.iter().find(|sample| {
            sample.alpha_label == alpha.signal.rule_label
                && sample.direction == alpha.signal.direction
        }) {
            debug!(
                "skip continued alpha {} {:?}; active entry={:.2}",
                alpha.signal.rule_label, alpha.signal.direction, active_sample.entry_price
            );
            return false;
        }
        let registration_blockers = alpha_paper_registration_blockers(decision, &self.live_window);
        if !registration_blockers.is_empty() {
            let blockers = registration_blockers.join("；");
            debug!(
                "skip alpha paper sample {} because registration gate failed: {blockers}",
                alpha.signal.rule_label
            );
            return false;
        }

        let signal_ts = self.live_window.price_last_update.timestamp_millis();
        let max_hold_minutes = 10;
        let signal_id = format!(
            "{}:{}:{}",
            signal_ts,
            alpha.signal.rule_label,
            cn_direction(alpha.signal.direction)
        );
        if self
            .pending_alpha_paper_settlements
            .iter()
            .any(|sample| sample.signal_id == signal_id)
        {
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
        self.pending_alpha_paper_settlements
            .push(PendingAlphaPaperSettlement {
                signal_id,
                signal_ts,
                settle_due_ts: signal_ts + (max_hold_minutes as i64 * 60_000),
                alpha_label: alpha.signal.rule_label.clone(),
                direction: alpha.signal.direction,
                grade: alpha.signal.expectancy_grade,
                score: alpha.signal.score,
                expectancy_r: alpha.signal.expectancy_r,
                win_rate: alpha.signal.win_rate,
                risk_bps: alpha.signal.risk_bps,
                payout_r: alpha.signal.payout_r,
                max_hold_minutes,
                entry_price,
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
            });
        if self.quiet_startup {
            println!(
                "[纸面登记] {} {} | 入场={:.2} | 结算={}分钟后 | CSV={}",
                alpha.signal.rule_label,
                cn_direction(alpha.signal.direction),
                entry_price,
                max_hold_minutes,
                self.config.alert.alpha_paper_settlement_csv_path
            );
        }
        true
    }

    pub(super) fn settle_due_alpha_paper_samples(&mut self) -> anyhow::Result<()> {
        if self.pending_alpha_paper_settlements.is_empty() {
            return Ok(());
        }
        let now_ts = self.live_window.price_last_update.timestamp_millis();
        let settle_price = self.live_window.current_price;
        if settle_price <= 0.0 {
            return Ok(());
        }

        let mut pending = Vec::with_capacity(self.pending_alpha_paper_settlements.len());
        let mut settled = Vec::new();
        for sample in self.pending_alpha_paper_settlements.drain(..) {
            if now_ts >= sample.settle_due_ts {
                settled.push(sample);
            } else {
                pending.push(sample);
            }
        }
        self.pending_alpha_paper_settlements = pending;

        let mut latest_settle_time = None;
        for sample in settled {
            let outcome = alpha_paper_outcome(sample.direction, sample.entry_price, settle_price);
            self.alpha_paper_settled += 1;
            if outcome.win {
                self.alpha_paper_wins += 1;
            }
            let cumulative_win_rate = if self.alpha_paper_settled == 0 {
                0.0
            } else {
                self.alpha_paper_wins as f64 / self.alpha_paper_settled as f64
            };
            let row = AlphaPaperSettlementCsvRow {
                signal_time: format_local_time_ms(sample.signal_ts),
                settle_time: format_local_time(self.live_window.price_last_update),
                alpha: sample.alpha_label.clone(),
                direction: cn_direction(sample.direction).to_string(),
                grade: sample.grade.label().to_string(),
                score: sample.score,
                entry_price: sample.entry_price,
                settle_price,
                return_bps: outcome.return_bps,
                outcome: outcome.label.to_string(),
                win: outcome.win,
                scan_minute: sample.scan_minute,
                expectancy_r: sample.expectancy_r,
                win_rate_at_signal: sample.win_rate,
                risk_bps: sample.risk_bps,
                payout_r: sample.payout_r,
                max_hold_minutes: sample.max_hold_minutes,
                kline_time: format_local_time_ms(sample.kline_ts),
                liquidity_time: sample
                    .liquidity_generated_at
                    .map(format_local_time)
                    .unwrap_or_else(|| "-".to_string()),
                liquidity_age_ms_at_signal: sample.liquidity_age_ms_at_signal,
                period: sample.period.clone(),
                period_start_time: format_local_time_ms(sample.signal_ts),
                period_end_time: format_local_time_ms(sample.settle_due_ts),
                entry_reason: sample.entry_reason.clone(),
                decision_reasons: sample.decision_reasons.clone(),
                signal_reasons: sample.signal_reasons.clone(),
                alpha_blockers: sample.alpha_blockers.clone(),
                liquidity_confirmed: sample.liquidity_confirmed,
                liquidity_blockers: sample.liquidity_blockers.clone(),
                data_health: sample.data_health.clone(),
                kline_structure: sample.kline_structure.clone(),
                kline_quality_score: sample.kline_quality_score,
                kline_position_in_range: sample.kline_position_in_range,
                supertrend_1m: sample.supertrend_1m.clone(),
                supertrend_5m: sample.supertrend_5m.clone(),
                pullback_summary: sample.pullback_summary.clone(),
                liquidity_summary: sample.liquidity_summary.clone(),
                feature_snapshot_json: sample.feature_snapshot_json.clone(),
                alpha_candidates_json: sample.alpha_candidates_json.clone(),
                liquidity_snapshot_json: sample.liquidity_snapshot_json.clone(),
                cumulative_samples: self.alpha_paper_settled,
                cumulative_wins: self.alpha_paper_wins,
                cumulative_win_rate,
            };
            append_alpha_paper_settlement_csv(
                PathBuf::from(&self.config.alert.alpha_paper_settlement_csv_path),
                &row,
            )?;
            latest_settle_time = Some(format_local_time(self.live_window.price_last_update));
        }
        if self.quiet_startup {
            if let Some(latest_settle_time) = latest_settle_time {
                let cumulative_win_rate = if self.alpha_paper_settled == 0 {
                    0.0
                } else {
                    self.alpha_paper_wins as f64 / self.alpha_paper_settled as f64
                };
                println!(
                    "{}",
                    format_alpha_paper_terminal_summary(
                        self.alpha_paper_wins,
                        self.alpha_paper_settled,
                        cumulative_win_rate,
                        &latest_settle_time
                    )
                );
            }
        }
        Ok(())
    }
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
