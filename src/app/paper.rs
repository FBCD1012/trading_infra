use std::path::{Path, PathBuf};

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use tracing::{debug, warn};

use super::{
    App,
    display::{
        cn_direction, format_estimated_liquidation_map_compact, format_liquidation_flow_compact,
        format_local_time, format_local_time_ms, format_volume_profiles_compact,
        optional_i64_label, style_terminal_pulse, terminal_effects_enabled,
    },
    logging::{env_flag_enabled, join_text, to_json_string},
    paper_csv::{AlphaPaperSettlementCsvRow, append_alpha_paper_settlement_csv},
    paper_registration::{alpha_paper_registration_blockers, alpha_startup_warmup_blockers},
};
use crate::{
    alpha::{AlphaDecision, AlphaExpectancyGrade, select_best_alpha_decision_for_stage},
    config::AlphaRuleStage,
    event_contract::{EventContractPayoff, EventOutcome},
    storage::{StorageRetention, rotate_compressed_if_needed},
    types::{DataHealth, MarketDecision, MarketDirection},
};

#[derive(Debug, Clone, Serialize, Deserialize)]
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

pub(super) fn pending_alpha_paper_settlements_path(config: &crate::config::Config) -> PathBuf {
    PathBuf::from(format!(
        "{}.pending.json",
        config.alert.alpha_paper_settlement_csv_path
    ))
}

pub(super) fn disabled_pending_alpha_paper_settlements_path(path: &Path) -> PathBuf {
    PathBuf::from(format!("{}.disabled", path.display()))
}

fn quarantine_pending_alpha_paper_settlements(path: &Path) -> anyhow::Result<PathBuf> {
    let primary = disabled_pending_alpha_paper_settlements_path(path);
    let destination = if primary.exists() {
        PathBuf::from(format!(
            "{}.{}",
            primary.display(),
            Utc::now().timestamp_millis()
        ))
    } else {
        primary
    };
    std::fs::rename(path, &destination)?;
    Ok(destination)
}

pub(super) fn load_pending_alpha_paper_settlements(
    config: &crate::config::Config,
) -> Vec<PendingAlphaPaperSettlement> {
    let path = pending_alpha_paper_settlements_path(config);
    if !path.exists() {
        return Vec::new();
    }
    if !config.alpha.restore_pending_on_startup {
        match quarantine_pending_alpha_paper_settlements(&path) {
            Ok(destination) => warn!(
                "alpha paper pending restore disabled; quarantined {} to {}",
                path.display(),
                destination.display()
            ),
            Err(err) => warn!(
                "alpha paper pending restore disabled but failed to quarantine {}: {err:#}",
                path.display()
            ),
        }
        return Vec::new();
    }
    match std::fs::read_to_string(&path)
        .ok()
        .and_then(|raw| serde_json::from_str::<Vec<PendingAlphaPaperSettlement>>(&raw).ok())
    {
        Some(samples) => samples,
        None => {
            warn!(
                "failed to load alpha paper pending settlements from {}; starting with empty pending queue",
                path.display()
            );
            Vec::new()
        }
    }
}

pub(super) fn persist_pending_alpha_paper_settlements(
    config: &crate::config::Config,
    samples: &[PendingAlphaPaperSettlement],
) -> anyhow::Result<()> {
    let path = pending_alpha_paper_settlements_path(config);
    if samples.is_empty() {
        if path.exists() {
            std::fs::remove_file(path)?;
        }
        return Ok(());
    }
    crate::storage::atomic_json::write_pretty(&path, samples)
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
    if return_bps > 0.0 {
        AlphaPaperOutcome {
            label: "WIN",
            win: true,
            return_bps,
            event_result_r: EventContractPayoff::standard().realized_r(EventOutcome::Win),
        }
    } else if return_bps < 0.0 {
        AlphaPaperOutcome {
            label: "LOSS",
            win: false,
            return_bps,
            event_result_r: EventContractPayoff::standard().realized_r(EventOutcome::Loss),
        }
    } else {
        AlphaPaperOutcome {
            label: "FLAT",
            win: false,
            return_bps,
            event_result_r: EventContractPayoff::standard().realized_r(EventOutcome::Flat),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct AlphaPaperExcursion {
    mfe_bps: f64,
    mae_bps: f64,
    mfe_r: f64,
    mae_r: f64,
    time_to_mfe_sec: Option<i64>,
    time_to_mae_sec: Option<i64>,
}

fn update_alpha_paper_excursion(sample: &mut PendingAlphaPaperSettlement, price: f64, ts_ms: i64) {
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

fn alpha_paper_excursion(sample: &PendingAlphaPaperSettlement) -> AlphaPaperExcursion {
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
    let risk_bps = sample.risk_bps.max(f64::EPSILON);
    AlphaPaperExcursion {
        mfe_bps,
        mae_bps,
        mfe_r: mfe_bps / risk_bps,
        mae_r: mae_bps / risk_bps,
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

fn classify_alpha_paper_loss(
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

pub(super) fn format_pending_alpha_paper_restore_summary(
    pending: &[PendingAlphaPaperSettlement],
    now_ts: i64,
) -> Option<String> {
    if pending.is_empty() {
        return None;
    }
    let overdue = pending
        .iter()
        .filter(|sample| now_ts >= sample.settle_due_ts)
        .count();
    let next_due = pending.iter().map(|sample| sample.settle_due_ts).min();
    let next_due_label = next_due
        .map(format_local_time_ms)
        .unwrap_or_else(|| "-".to_string());
    let mut text = format!(
        "[纸面恢复] 待结算={} | 已到期={} | 最近结算={}",
        pending.len(),
        overdue,
        next_due_label
    );
    if overdue > 0 {
        text.push_str(" | 会在拿到最新价格后补结算");
    }
    Some(text)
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
            });
        if let Err(err) = persist_pending_alpha_paper_settlements(
            &self.config,
            &self.pending_alpha_paper_settlements,
        ) {
            warn!("failed to persist alpha paper pending settlements: {err:#}");
        }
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
        for sample in &mut self.pending_alpha_paper_settlements {
            update_alpha_paper_excursion(sample, settle_price, now_ts);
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

        let mut terminal_settlements = Vec::new();
        for sample in settled {
            let outcome = alpha_paper_outcome(sample.direction, sample.entry_price, settle_price);
            let excursion = alpha_paper_excursion(&sample);
            let loss_category =
                classify_alpha_paper_loss(&outcome, &sample, excursion.mfe_bps, excursion.mae_bps);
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
                best_price: sample.best_price,
                worst_price: sample.worst_price,
                return_bps: outcome.return_bps,
                mfe_bps: excursion.mfe_bps,
                mae_bps: excursion.mae_bps,
                mfe_r: excursion.mfe_r,
                mae_r: excursion.mae_r,
                time_to_mfe_sec: excursion.time_to_mfe_sec,
                time_to_mae_sec: excursion.time_to_mae_sec,
                outcome: outcome.label.to_string(),
                event_result_r: outcome.event_result_r,
                win: outcome.win,
                loss_category,
                market_regime_label: sample.market_regime_label.clone(),
                market_regime_confidence: sample.market_regime_confidence,
                market_regime_direction: sample.market_regime_direction.clone(),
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
            let paper_path = PathBuf::from(&self.config.alert.alpha_paper_settlement_csv_path);
            rotate_compressed_if_needed(
                &paper_path,
                StorageRetention {
                    max_file_bytes: self.config.storage.max_file_bytes,
                    max_archives: self.config.storage.max_archives,
                },
            )?;
            append_alpha_paper_settlement_csv(paper_path, &row)?;
            terminal_settlements.push(format_alpha_paper_terminal_settlement(
                &row.alpha,
                &row.direction,
                &row.outcome,
                row.entry_price,
                row.settle_price,
                row.return_bps,
                row.mfe_bps,
                row.mae_bps,
                &row.loss_category,
                self.alpha_paper_wins,
                self.alpha_paper_settled,
                cumulative_win_rate,
                &row.settle_time,
            ));
        }
        if let Err(err) = persist_pending_alpha_paper_settlements(
            &self.config,
            &self.pending_alpha_paper_settlements,
        ) {
            warn!("failed to persist alpha paper pending settlements after settlement: {err:#}");
        }
        if self.quiet_startup {
            for line in terminal_settlements {
                println!(
                    "{}",
                    style_terminal_pulse(&line, terminal_effects_enabled())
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
