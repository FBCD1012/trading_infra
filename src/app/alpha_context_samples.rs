use std::{
    collections::{HashMap, HashSet, VecDeque},
    fs,
    path::{Path, PathBuf},
};

use anyhow::Context;
use chrono::{DateTime, SecondsFormat, Utc};
use serde::{Deserialize, Serialize};
use tracing::warn;

use super::{
    csv_writer::{CsvHeaderPolicy, append_csv_row, prepare_csv_header},
    display::cn_direction,
    logging::{env_flag_enabled, join_text},
    polymarket_context::ResearchSampleRef,
};
use crate::{
    alpha::AlphaRuleId,
    config::{AlphaRuleStage, Config, SettlementLaneMode},
    event_contract::{EventContractPayoff, EventOutcome, SETTLEMENT_HORIZON_SECS},
    liquidity::{
        domain::types::{CvdTrend, DepthPressure, MultiWindowFlowState, VolumeProfilePosition},
        service::contracts::LiquidityApiSnapshotV1,
    },
    research::three_state::{ThreeStateInput, classify_three_state},
    types::{MarketDecision, MarketDirection},
};

use super::pre_strategy::{PreStrategyMarketContext, classify_pre_strategy_market_state};

const HORIZON_SEC: i64 = SETTLEMENT_HORIZON_SECS as i64;

#[derive(Debug, Clone)]
pub(super) struct AlphaContextSampleCollector {
    enabled: bool,
    path: PathBuf,
    pending_path: PathBuf,
    pending: VecDeque<PendingAlphaContext>,
    active_signals: HashSet<AlphaSignalKey>,
    stages: HashMap<AlphaRuleId, AlphaRuleStage>,
    retention: crate::storage::StorageRetention,
    slo_dir: PathBuf,
    max_markout_lag_ms: i64,
    mode: SettlementLaneMode,
    kernel_registration_history: VecDeque<PendingAlphaContext>,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Hash)]
struct AlphaSignalKey {
    rule_id: AlphaRuleId,
    direction: MarketDirection,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct PersistedCollectorState {
    #[serde(default)]
    pending: VecDeque<PendingAlphaContext>,
    #[serde(default)]
    active_signals: HashSet<AlphaSignalKey>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(super) struct PendingAlphaContext {
    pub(super) sample_id: String,
    #[serde(default = "legacy_settlement_price_protocol")]
    pub(super) settlement_price_protocol: String,
    pub(super) sample_time: String,
    pub(super) sample_ts_ms: i64,
    pub(super) entry_price: f64,
    pub(super) direction: MarketDirection,
    pub(super) alpha_rule_id: String,
    pub(super) alpha_label: String,
    pub(super) alpha_stage: String,
    pub(super) alpha_score: u32,
    pub(super) alpha_expectancy_r: f64,
    pub(super) alpha_win_rate: f64,
    #[serde(default = "legacy_expectancy_source")]
    pub(super) alpha_expectancy_source: String,
    pub(super) alpha_matched: bool,
    pub(super) alpha_selected: bool,
    pub(super) alpha_execution_allowed: bool,
    pub(super) alpha_shadow_only: bool,
    pub(super) alpha_blockers: String,
    pub(super) flow_state: String,
    pub(super) cvd_trend: String,
    pub(super) depth_pressure: String,
    pub(super) vp_10m_position: String,
    pub(super) vp_10m_poc: Option<f64>,
    pub(super) vp_10m_delta: Option<f64>,
    pub(super) research_action: String,
    pub(super) research_direction: String,
    pub(super) research_reason: String,
    #[serde(default)]
    pub(super) pre_strategy_state: String,
    #[serde(default)]
    pub(super) pre_strategy_reason: String,
    pub(super) data_confidence: String,
    pub(super) execution_grade: bool,
    pub(super) max_latency_ms: Option<i64>,
    pub(super) orderbook_age_ms: Option<i64>,
    pub(super) best_price: f64,
    pub(super) worst_price: f64,
}

#[derive(Debug, Clone, PartialEq)]
pub(super) struct AlphaContextSettlement {
    pub compatibility: crate::settlement::SettlementCompatibilityContract,
}

#[derive(Debug, Clone, Default)]
struct RealtimeContext {
    flow_state: String,
    cvd_trend: String,
    depth_pressure: String,
    vp_10m_position: String,
    vp_10m_poc: Option<f64>,
    vp_10m_delta: Option<f64>,
    research_action: String,
    research_direction: String,
    research_reason: String,
    data_confidence: String,
    execution_grade: bool,
    max_latency_ms: Option<i64>,
    orderbook_age_ms: Option<i64>,
}

impl AlphaContextSampleCollector {
    pub(super) fn new(config: &Config) -> Self {
        let mode = config
            .settlement
            .mode(crate::config::SettlementLane::AlphaContext);
        let path = PathBuf::from(&config.alert.alpha_context_markouts_csv_path);
        if let Err(error) = prepare_csv_header(
            &path,
            ALPHA_CONTEXT_HEADER,
            CsvHeaderPolicy::RotateTimestampedLegacyExtensionOnMismatch,
        ) {
            warn!("failed to prepare alpha context markout CSV: {error:#}");
        }
        let pending_path = PathBuf::from(format!("{}.pending.json", path.display()));
        let mut state = load_collector_state(&pending_path).unwrap_or_else(|err| {
            warn!("failed to restore pending alpha context samples: {err:#}");
            PersistedCollectorState::default()
        });
        if mode != SettlementLaneMode::Kernel {
            reconcile_settled_pending(&mut state, &path, &pending_path);
        }
        let mut active_signals = state.active_signals;
        active_signals.extend(state.pending.iter().filter_map(signal_key_from_pending));
        let pending = if mode == SettlementLaneMode::Kernel {
            VecDeque::new()
        } else {
            state.pending
        };
        Self {
            enabled: !env_flag_enabled("DISABLE_ALPHA_CONTEXT_SAMPLES")
                && !config
                    .alert
                    .alpha_context_markouts_csv_path
                    .trim()
                    .is_empty(),
            path,
            pending_path,
            pending,
            active_signals,
            stages: AlphaRuleId::default_order()
                .into_iter()
                .filter_map(|rule_id| {
                    config
                        .alpha
                        .stage_for_rule_id(rule_id)
                        .map(|stage| (rule_id, stage))
                })
                .collect(),
            retention: crate::storage::StorageRetention {
                max_file_bytes: config.storage.max_file_bytes,
                max_archives: config.storage.max_archives,
            },
            slo_dir: PathBuf::from(&config.slo.artifacts_dir),
            max_markout_lag_ms: config.microstructure_samples.max_markout_lag_ms.max(0),
            mode,
            kernel_registration_history: VecDeque::new(),
        }
    }

    pub(super) fn observe_agg_trades(
        &mut self,
        trades: &[crate::liquidity::service::contracts::AggTradeSnapshot],
    ) -> Vec<AlphaContextSettlement> {
        if self.mode == SettlementLaneMode::Kernel {
            return Vec::new();
        }
        let mut ordered = trades
            .iter()
            .filter(|trade| trade.price.is_finite() && trade.price > 0.0)
            .collect::<Vec<_>>();
        ordered.sort_by(|left, right| {
            left.ts
                .cmp(&right.ts)
                .then_with(|| left.aggregate_trade_id.cmp(&right.aggregate_trade_id))
        });
        ordered
            .into_iter()
            .flat_map(|trade| self.observe_price(trade.ts.timestamp_millis(), trade.price))
            .collect()
    }

    fn observe_price(&mut self, now_ts: i64, price: f64) -> Vec<AlphaContextSettlement> {
        if !self.enabled || self.pending.is_empty() {
            return Vec::new();
        }
        for pending in &mut self.pending {
            if now_ts >= pending.sample_ts_ms {
                update_excursion(pending, price);
            }
        }

        let mut remaining = VecDeque::with_capacity(self.pending.len());
        let mut changed = false;
        let mut storage_failure = None;
        let mut dropped_late = 0_u64;
        let mut settlements = Vec::new();
        for pending in self.pending.drain(..) {
            let target_ts = pending.sample_ts_ms + HORIZON_SEC * 1_000;
            if now_ts < target_ts {
                remaining.push_back(pending);
                continue;
            }
            if now_ts.saturating_sub(target_ts) > self.max_markout_lag_ms {
                match append_settlement(&self.path, &self.retention, &pending, price, now_ts, false)
                {
                    Ok(settlement) => settlements.push(settlement),
                    Err(err) => {
                        storage_failure = Some(format!("{err:#}"));
                        remaining.push_back(pending);
                        continue;
                    }
                }
                dropped_late += 1;
                changed = true;
                continue;
            }
            match append_settlement(&self.path, &self.retention, &pending, price, now_ts, true) {
                Ok(settlement) => {
                    settlements.push(settlement);
                    changed = true;
                }
                Err(err) => {
                    storage_failure = Some(format!("{err:#}"));
                    remaining.push_back(pending);
                }
            }
        }
        self.pending = remaining;
        if let Some(message) = storage_failure {
            let err = anyhow::anyhow!(message);
            self.record_storage_failure("alpha_context_markout", &err);
        }
        if dropped_late > 0 {
            self.record_markout_timeliness_drop(dropped_late);
        }
        if changed {
            self.persist_pending();
        }
        settlements
    }

    pub(super) fn observe_decision_with_kernel(
        &mut self,
        decision: &MarketDecision,
        pre_strategy_context: Option<PreStrategyMarketContext>,
        kernel: &mut crate::settlement::SettlementKernel,
    ) -> Vec<ResearchSampleRef> {
        self.observe_decision_inner(decision, pre_strategy_context, Some(kernel))
    }

    fn observe_decision_inner(
        &mut self,
        decision: &MarketDecision,
        pre_strategy_context: Option<PreStrategyMarketContext>,
        mut kernel: Option<&mut crate::settlement::SettlementKernel>,
    ) -> Vec<ResearchSampleRef> {
        if !self.enabled {
            return Vec::new();
        }
        let pending_len_before = self.pending.len();
        let active_signals_before = self.active_signals.clone();
        let matched_keys = decision
            .alpha_candidates
            .iter()
            .filter(|candidate| candidate.matched)
            .map(signal_key_from_candidate)
            .collect::<HashSet<_>>();
        let lifecycle_changed = rearm_missing_signals(&mut self.active_signals, matched_keys);
        let Some(snapshot) = decision.liquidity_context.as_ref() else {
            if lifecycle_changed && self.mode != SettlementLaneMode::Kernel {
                self.persist_pending();
            }
            return Vec::new();
        };
        let current_price = snapshot.snapshot.liquidity_map.current_price;
        if current_price <= 0.0 {
            return Vec::new();
        }
        let context = realtime_context(snapshot);
        let pre_strategy_context =
            pre_strategy_context.unwrap_or_else(|| classify_pre_strategy_market_state(snapshot));
        let selected = decision.alpha_decision.as_ref();
        let signal_ts = snapshot.generated_at.timestamp_millis();
        self.kernel_registration_history
            .retain(|sample| signal_ts < sample.sample_ts_ms.saturating_add(HORIZON_SEC * 1_000));
        let mut added = lifecycle_changed;
        let mut sample_refs = Vec::new();

        for candidate in decision
            .alpha_candidates
            .iter()
            .filter(|candidate| candidate.matched)
        {
            let signal_key = signal_key_from_candidate(candidate);
            let cooldown_history = if self.mode == SettlementLaneMode::Kernel {
                &self.kernel_registration_history
            } else {
                &self.pending
            };
            if has_pending_registration_cooldown(cooldown_history, signal_key, signal_ts) {
                continue;
            }
            if !register_signal_once(&mut self.active_signals, signal_key) {
                continue;
            }
            let sample_id = format!(
                "{}:{}:{}:{}",
                signal_ts,
                candidate.rule_id,
                candidate.rule_label,
                cn_direction(candidate.direction)
            );
            let selected = selected.filter(|alpha| {
                alpha.signal.rule_id == candidate.rule_id
                    && alpha.signal.direction == candidate.direction
            });
            let mut blockers = candidate.blockers.clone();
            if let Some(alpha) = selected {
                blockers.extend(alpha.blockers.clone());
            }
            blockers.sort();
            blockers.dedup();
            let entry_price = current_price;
            let pending = PendingAlphaContext {
                sample_id,
                settlement_price_protocol: crate::event_contract::SETTLEMENT_PRICE_PROTOCOL
                    .to_string(),
                sample_time: snapshot
                    .generated_at
                    .to_rfc3339_opts(SecondsFormat::Millis, true),
                sample_ts_ms: signal_ts,
                entry_price,
                direction: candidate.direction,
                alpha_rule_id: candidate.rule_id.to_string(),
                alpha_label: candidate.rule_label.clone(),
                alpha_stage: stage_label(&candidate.rule_id, &self.stages),
                alpha_score: candidate.score,
                alpha_expectancy_r: candidate.expectancy_r,
                alpha_win_rate: candidate.win_rate,
                alpha_expectancy_source: crate::alpha::metadata::REFERENCE_EXPECTANCY_SOURCE
                    .to_string(),
                alpha_matched: candidate.matched,
                alpha_selected: selected.is_some(),
                alpha_execution_allowed: selected.is_some_and(|alpha| alpha.execution_allowed),
                alpha_shadow_only: selected.is_none_or(|alpha| alpha.shadow_only),
                alpha_blockers: join_text(&blockers),
                flow_state: context.flow_state.clone(),
                cvd_trend: context.cvd_trend.clone(),
                depth_pressure: context.depth_pressure.clone(),
                vp_10m_position: context.vp_10m_position.clone(),
                vp_10m_poc: context.vp_10m_poc,
                vp_10m_delta: context.vp_10m_delta,
                research_action: context.research_action.clone(),
                research_direction: context.research_direction.clone(),
                research_reason: context.research_reason.clone(),
                pre_strategy_state: format!("{:?}", pre_strategy_context.state),
                pre_strategy_reason: pre_strategy_context.reason.to_string(),
                data_confidence: context.data_confidence.clone(),
                execution_grade: context.execution_grade,
                max_latency_ms: context.max_latency_ms,
                orderbook_age_ms: context.orderbook_age_ms,
                best_price: entry_price,
                worst_price: entry_price,
            };
            sample_refs.push(research_sample_ref(&pending));
            if self.mode != SettlementLaneMode::Legacy {
                let Some(kernel) = kernel.as_deref_mut() else {
                    self.active_signals.remove(&signal_key);
                    self.record_storage_failure(
                        "alpha_context_kernel_registration",
                        &anyhow::anyhow!(
                            "alpha context settlement kernel is required outside legacy mode"
                        ),
                    );
                    sample_refs.pop();
                    continue;
                };
                let draft = match super::alpha_context_settlement::task_draft(
                    &pending,
                    self.max_markout_lag_ms,
                ) {
                    Ok(draft) => draft,
                    Err(error) => {
                        self.active_signals.remove(&signal_key);
                        self.record_storage_failure("alpha_context_task_draft", &error);
                        sample_refs.pop();
                        continue;
                    }
                };
                if let Err(error) = kernel.register(&draft, signal_ts) {
                    self.active_signals.remove(&signal_key);
                    self.record_storage_failure("alpha_context_kernel_registration", &error);
                    sample_refs.pop();
                    continue;
                }
            }
            if self.mode == SettlementLaneMode::Kernel {
                self.kernel_registration_history.push_back(pending);
            } else {
                self.pending.push_back(pending);
            }
            added = true;
        }
        if added && self.mode != SettlementLaneMode::Kernel && !self.persist_pending() {
            self.pending.truncate(pending_len_before);
            self.active_signals = active_signals_before;
            return Vec::new();
        }
        sample_refs
    }

    fn persist_pending(&self) -> bool {
        if let Err(err) =
            persist_collector_state(&self.pending_path, &self.pending, &self.active_signals)
        {
            self.record_storage_failure("alpha_context_pending", &err);
            return false;
        }
        true
    }

    fn record_storage_failure(&self, operation: &str, err: &anyhow::Error) {
        warn!("{operation} write failed: {err:#}");
        if let Err(slo_err) = crate::slo::append_feed_observation_jsonl(
            &self.slo_dir,
            "alpha_context_storage",
            crate::slo::FeedObservation::dropped(1),
        ) {
            warn!("failed to append alpha context storage SLO: {slo_err:#}");
        }
    }

    fn record_markout_timeliness_drop(&self, count: u64) {
        warn!(
            "dropped {count} alpha context markout(s) after exceeding {}ms lag",
            self.max_markout_lag_ms
        );
        if let Err(err) = crate::slo::append_feed_observation_jsonl(
            &self.slo_dir,
            "alpha_context_markout_timeliness",
            crate::slo::FeedObservation::dropped(count),
        ) {
            warn!("failed to append alpha context markout timeliness SLO: {err:#}");
        }
    }
}

fn research_sample_ref(pending: &PendingAlphaContext) -> ResearchSampleRef {
    ResearchSampleRef {
        source_kind: "alpha".into(),
        sample_id: pending.sample_id.clone(),
        sample_time: pending.sample_time.clone(),
        sample_ts_ms: pending.sample_ts_ms,
        alpha_rule_id: pending.alpha_rule_id.clone(),
        alpha_label: pending.alpha_label.clone(),
        alpha_stage: pending.alpha_stage.clone(),
        alpha_direction: format!("{:?}", pending.direction),
        flow_state: pending.flow_state.clone(),
        cvd_trend: pending.cvd_trend.clone(),
        depth_pressure: pending.depth_pressure.clone(),
        vp_10m_position: pending.vp_10m_position.clone(),
        research_direction: pending.research_direction.clone(),
        execution_grade: pending.execution_grade,
        ..ResearchSampleRef::default()
    }
}

fn stage_label(rule_id: &AlphaRuleId, stages: &HashMap<AlphaRuleId, AlphaRuleStage>) -> String {
    match stages.get(rule_id) {
        Some(AlphaRuleStage::Live) => "Live".to_string(),
        Some(AlphaRuleStage::Paper) => "Paper".to_string(),
        Some(AlphaRuleStage::Research) => "Research".to_string(),
        None => "Unknown".to_string(),
    }
}

fn realtime_context(snapshot: &LiquidityApiSnapshotV1) -> RealtimeContext {
    let payload = &snapshot.snapshot;
    let monitor = payload
        .liquidity_map
        .monitor
        .as_ref()
        .or(payload.monitor.as_ref());
    let trade_flow = monitor.and_then(|monitor| monitor.trade_flow.as_ref());
    let vp = monitor.and_then(|monitor| {
        monitor
            .volume_profiles
            .iter()
            .find(|profile| profile.window_secs == 600)
            .or_else(|| monitor.volume_profiles.first())
    });
    let flow_state = trade_flow
        .map(|flow| flow.multi_window_flow_state)
        .unwrap_or(MultiWindowFlowState::Unavailable);
    let cvd_trend = trade_flow
        .map(|flow| flow.cvd_trend)
        .unwrap_or(CvdTrend::Unavailable);
    let depth_pressure = monitor
        .map(|monitor| monitor.depth_pressure)
        .unwrap_or(DepthPressure::Unavailable);
    let vp_position = vp
        .map(|profile| profile.current_position)
        .unwrap_or(VolumeProfilePosition::Unknown);
    let decision = classify_three_state(ThreeStateInput {
        flow_state,
        cvd_trend,
        depth_pressure,
        data_ready: matches!(
            payload.data_confidence,
            crate::types::DataConfidence::High | crate::types::DataConfidence::Medium
        ),
        execution_grade: payload.is_execution_grade && payload.latency.is_execution_grade,
        latency_ms: payload.latency.max_total_latency_ms,
        orderbook_age_ms: payload.latency.max_orderbook_age_ms,
        price_change_60s_bps: trade_flow.and_then(|flow| flow.price_change_60s_bps),
        price_change_300s_bps: trade_flow.and_then(|flow| flow_price_change(flow, 300)),
        price_change_600s_bps: trade_flow.and_then(|flow| flow_price_change(flow, 600)),
        vp_position,
    });
    RealtimeContext {
        flow_state: format!("{flow_state:?}"),
        cvd_trend: format!("{cvd_trend:?}"),
        depth_pressure: format!("{depth_pressure:?}"),
        vp_10m_position: format!("{vp_position:?}"),
        vp_10m_poc: vp.and_then(|profile| profile.poc_price),
        vp_10m_delta: vp.map(|profile| profile.delta_volume),
        research_action: decision.action.as_str().to_string(),
        research_direction: decision.direction.as_str().to_string(),
        research_reason: decision.reason.as_str().to_string(),
        data_confidence: format!("{:?}", payload.data_confidence),
        execution_grade: payload.is_execution_grade && payload.latency.is_execution_grade,
        max_latency_ms: payload.latency.max_total_latency_ms,
        orderbook_age_ms: payload.latency.max_orderbook_age_ms,
    }
}

fn flow_price_change(
    flow: &crate::liquidity::domain::types::TradeFlowSummary,
    window_secs: u64,
) -> Option<f64> {
    flow.flow_windows
        .iter()
        .find(|window| window.window_secs == window_secs)
        .and_then(|window| window.price_change_bps)
}

pub(super) fn update_excursion(pending: &mut PendingAlphaContext, price: f64) {
    if price <= 0.0 {
        return;
    }
    match pending.direction {
        MarketDirection::Long => {
            pending.best_price = pending.best_price.max(price);
            pending.worst_price = pending.worst_price.min(price);
        }
        MarketDirection::Short => {
            pending.best_price = pending.best_price.min(price);
            pending.worst_price = pending.worst_price.max(price);
        }
        MarketDirection::Range => {}
    }
}

fn directional_bps(direction: MarketDirection, entry: f64, price: f64) -> f64 {
    if entry <= 0.0 || price <= 0.0 {
        return 0.0;
    }
    let raw = (price / entry - 1.0) * 10_000.0;
    match direction {
        MarketDirection::Long => raw,
        MarketDirection::Short => -raw,
        MarketDirection::Range => 0.0,
    }
}

fn append_settlement(
    path: &Path,
    retention: &crate::storage::StorageRetention,
    pending: &PendingAlphaContext,
    price: f64,
    actual_ts: i64,
    timely: bool,
) -> anyhow::Result<AlphaContextSettlement> {
    let fields = settlement_fields(pending, price, actual_ts, timely);
    let compatibility = settlement_compatibility(pending, price, actual_ts, timely)?;
    crate::storage::rotate_compressed_if_needed(path, *retention)?;
    append_csv_row(
        path,
        ALPHA_CONTEXT_HEADER,
        &fields,
        CsvHeaderPolicy::RotateTimestampedLegacyExtensionOnMismatch,
    )?;
    Ok(AlphaContextSettlement { compatibility })
}

pub(super) fn settlement_fields(
    pending: &PendingAlphaContext,
    price: f64,
    actual_ts: i64,
    timely: bool,
) -> Vec<String> {
    let raw_markout_bps = directional_bps(pending.direction, pending.entry_price, price);
    let outcome =
        crate::event_contract::directional_outcome(pending.direction, pending.entry_price, price);
    let payoff = timely.then(|| EventContractPayoff::standard().realized_r(outcome));
    let mfe_bps =
        directional_bps(pending.direction, pending.entry_price, pending.best_price).max(0.0);
    let mae_bps =
        directional_bps(pending.direction, pending.entry_price, pending.worst_price).min(0.0);
    vec![
        "alpha_context_markout.v4".to_string(),
        pending.sample_id.clone(),
        "AggTradeLast".to_string(),
        crate::event_contract::SETTLEMENT_PRICE_PROTOCOL.to_string(),
        timely.to_string(),
        pending.sample_id.clone(),
        pending.sample_time.clone(),
        format_time_ms(pending.sample_ts_ms + HORIZON_SEC * 1_000),
        format_time_ms(actual_ts),
        actual_ts
            .saturating_sub(pending.sample_ts_ms + HORIZON_SEC * 1_000)
            .max(0)
            .to_string(),
        HORIZON_SEC.to_string(),
        pending.alpha_rule_id.clone(),
        pending.alpha_label.clone(),
        pending.alpha_stage.clone(),
        cn_direction(pending.direction).to_string(),
        pending.alpha_score.to_string(),
        format!("{:.6}", pending.alpha_expectancy_r),
        format!("{:.6}", pending.alpha_win_rate),
        pending.alpha_expectancy_source.clone(),
        pending.alpha_matched.to_string(),
        pending.alpha_selected.to_string(),
        pending.alpha_execution_allowed.to_string(),
        pending.alpha_shadow_only.to_string(),
        pending.alpha_blockers.clone(),
        format!("{:.2}", pending.entry_price),
        format!("{:.2}", price),
        format!("{:.4}", raw_markout_bps),
        payoff
            .map(|value| format!("{value:.6}"))
            .unwrap_or_default(),
        if timely {
            format!("{outcome:?}")
        } else {
            "INVALID_LATE".to_string()
        },
        timely
            .then(|| (outcome == EventOutcome::Win).to_string())
            .unwrap_or_default(),
        format!("{:.4}", mfe_bps),
        format!("{:.4}", mae_bps),
        pending.flow_state.clone(),
        pending.cvd_trend.clone(),
        pending.depth_pressure.clone(),
        pending.vp_10m_position.clone(),
        optional_f64(pending.vp_10m_poc),
        optional_f64(pending.vp_10m_delta),
        pending.research_action.clone(),
        pending.research_direction.clone(),
        pending.research_reason.clone(),
        pending.pre_strategy_state.clone(),
        pending.pre_strategy_reason.clone(),
        pending.data_confidence.clone(),
        pending.execution_grade.to_string(),
        optional_i64(pending.max_latency_ms),
        optional_i64(pending.orderbook_age_ms),
    ]
}

pub(super) fn settlement_compatibility(
    pending: &PendingAlphaContext,
    price: f64,
    actual_ts: i64,
    timely: bool,
) -> anyhow::Result<crate::settlement::SettlementCompatibilityContract> {
    let outcome =
        crate::event_contract::directional_outcome(pending.direction, pending.entry_price, price);
    Ok(crate::settlement::SettlementCompatibilityContract {
        settlement_id: crate::settlement::SettlementId::new(
            crate::config::SettlementLane::AlphaContext,
            &pending.sample_id,
        )?,
        price,
        outcome: if timely {
            format!("{outcome:?}")
        } else {
            "INVALID_LATE".into()
        },
        lag_ms: actual_ts
            .saturating_sub(pending.sample_ts_ms + HORIZON_SEC * 1_000)
            .max(0),
        mfe_bps: Some(
            directional_bps(pending.direction, pending.entry_price, pending.best_price).max(0.0),
        ),
        mae_bps: Some(
            directional_bps(pending.direction, pending.entry_price, pending.worst_price).min(0.0),
        ),
    })
}

fn format_time_ms(ts_ms: i64) -> String {
    DateTime::from_timestamp_millis(ts_ms)
        .unwrap_or_else(Utc::now)
        .to_rfc3339_opts(SecondsFormat::Millis, true)
}

fn optional_f64(value: Option<f64>) -> String {
    value.map(|value| format!("{value:.6}")).unwrap_or_default()
}

fn optional_i64(value: Option<i64>) -> String {
    value.map(|value| value.to_string()).unwrap_or_default()
}

fn signal_key_from_candidate(candidate: &crate::alpha::AlphaCandidate) -> AlphaSignalKey {
    AlphaSignalKey {
        rule_id: candidate.rule_id,
        direction: candidate.direction,
    }
}

fn signal_key_from_pending(pending: &PendingAlphaContext) -> Option<AlphaSignalKey> {
    Some(AlphaSignalKey {
        rule_id: pending.alpha_rule_id.parse().ok()?,
        direction: pending.direction,
    })
}

fn register_signal_once(active_signals: &mut HashSet<AlphaSignalKey>, key: AlphaSignalKey) -> bool {
    active_signals.insert(key)
}

fn has_pending_registration_cooldown(
    pending: &VecDeque<PendingAlphaContext>,
    key: AlphaSignalKey,
    signal_ts_ms: i64,
) -> bool {
    key.rule_id == AlphaRuleId::MsrRevLong
        && pending.iter().any(|sample| {
            signal_key_from_pending(sample) == Some(key)
                && signal_ts_ms < sample.sample_ts_ms.saturating_add(HORIZON_SEC * 1_000)
        })
}

fn rearm_missing_signals<I>(
    active_signals: &mut HashSet<AlphaSignalKey>,
    matched_signals: I,
) -> bool
where
    I: IntoIterator<Item = AlphaSignalKey>,
{
    let matched_signals = matched_signals.into_iter().collect::<HashSet<_>>();
    let before = active_signals.len();
    active_signals.retain(|key| matched_signals.contains(key));
    active_signals.len() != before
}

fn load_collector_state(path: &Path) -> anyhow::Result<PersistedCollectorState> {
    if !path.exists() {
        return Ok(PersistedCollectorState::default());
    }
    let raw =
        fs::read_to_string(path).with_context(|| format!("failed to read {}", path.display()))?;
    if let Ok(state) = serde_json::from_str(&raw) {
        return Ok(state);
    }
    let pending = serde_json::from_str::<VecDeque<PendingAlphaContext>>(&raw)?;
    let active_signals = pending.iter().filter_map(signal_key_from_pending).collect();
    Ok(PersistedCollectorState {
        pending,
        active_signals,
    })
}

fn persist_collector_state(
    path: &Path,
    pending: &VecDeque<PendingAlphaContext>,
    active_signals: &HashSet<AlphaSignalKey>,
) -> anyhow::Result<()> {
    if pending.is_empty() && active_signals.is_empty() {
        if path.exists() {
            fs::remove_file(path)?;
        }
        return Ok(());
    }
    let state = PersistedCollectorState {
        pending: pending.clone(),
        active_signals: active_signals.clone(),
    };
    crate::storage::atomic_json::write_pretty(path, &state)
}

fn reconcile_settled_pending(
    state: &mut PersistedCollectorState,
    markouts_path: &Path,
    pending_path: &Path,
) {
    let legacy_count = state
        .pending
        .iter()
        .filter(|sample| {
            sample.settlement_price_protocol != crate::event_contract::SETTLEMENT_PRICE_PROTOCOL
        })
        .count();
    state.pending.retain(|sample| {
        sample.settlement_price_protocol == crate::event_contract::SETTLEMENT_PRICE_PROTOCOL
    });
    if legacy_count > 0 {
        warn!(
            "discarded {legacy_count} alpha context pending sample(s) from an incompatible settlement protocol"
        );
    }
    let settled =
        match super::settlement_reconciliation::load_csv_ids(markouts_path, "settlement_id") {
            Ok(settled) => settled,
            Err(error) => {
                warn!(
                    "failed to reconcile alpha context settlements {}: {error:#}",
                    markouts_path.display()
                );
                return;
            }
        };
    let before = state.pending.len();
    state
        .pending
        .retain(|sample| !settled.contains(&sample.sample_id));
    if state.pending.len() != before
        && let Err(error) =
            persist_collector_state(pending_path, &state.pending, &state.active_signals)
    {
        warn!("failed to persist reconciled alpha context pending state: {error:#}");
    }
}

fn legacy_expectancy_source() -> String {
    crate::alpha::metadata::LEGACY_EXPECTANCY_SOURCE.to_string()
}

fn legacy_settlement_price_protocol() -> String {
    "legacy".to_string()
}

pub(super) const ALPHA_CONTEXT_HEADER: &str = "schema_version,settlement_id,settlement_price_source,settlement_price_protocol,timely,sample_id,sample_time,target_markout_time,actual_markout_time,markout_lag_ms,horizon_sec,alpha_rule_id,alpha_label,alpha_stage,alpha_direction,alpha_score,alpha_expectancy_r,alpha_win_rate,alpha_expectancy_source,alpha_matched,alpha_selected,alpha_execution_allowed,alpha_shadow_only,alpha_blockers,entry_price,settle_price,raw_markout_bps,event_result_r,outcome,win,mfe_bps,mae_bps,flow_state,cvd_trend,depth_pressure,vp_10m_position,vp_10m_poc,vp_10m_delta,research_action,research_direction,research_reason,pre_strategy_state,pre_strategy_reason,data_confidence,execution_grade,max_latency_ms,orderbook_age_ms";

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::alpha_context_settlement::{
        AlphaContextSettlementAdapter, resolve_alpha_context_payload, task_draft,
    };
    use crate::{
        config::{SettlementLane, SettlementLaneMode},
        settlement::{SettlementAdapter, SettlementEvidence, SettlementId, StoredSettlementResult},
    };

    fn pending(direction: MarketDirection, selected: bool) -> PendingAlphaContext {
        PendingAlphaContext {
            sample_id: format!("alpha-{direction:?}-{selected}"),
            settlement_price_protocol: crate::event_contract::SETTLEMENT_PRICE_PROTOCOL.into(),
            sample_time: "1970-01-01T00:00:01.000Z".into(),
            sample_ts_ms: 1_000,
            entry_price: 100.0,
            direction,
            alpha_rule_id: "R2S-HQ".into(),
            alpha_label: "R2S-HQ".into(),
            alpha_stage: "Research".into(),
            alpha_score: 72,
            alpha_expectancy_r: 0.12,
            alpha_win_rate: 0.61,
            alpha_expectancy_source: crate::alpha::metadata::REFERENCE_EXPECTANCY_SOURCE.into(),
            alpha_matched: true,
            alpha_selected: selected,
            alpha_execution_allowed: selected,
            alpha_shadow_only: !selected,
            alpha_blockers: if selected {
                String::new()
            } else {
                "not_selected".into()
            },
            flow_state: "ValidContinuation".into(),
            cvd_trend: "Down".into(),
            depth_pressure: "SellStrengthening".into(),
            vp_10m_position: "InsideValueArea".into(),
            vp_10m_poc: Some(99.5),
            vp_10m_delta: Some(-12.0),
            research_action: "FOLLOW".into(),
            research_direction: "DOWN".into(),
            research_reason: "aligned".into(),
            pre_strategy_state: "Trend".into(),
            pre_strategy_reason: "flow_aligned".into(),
            data_confidence: "High".into(),
            execution_grade: true,
            max_latency_ms: Some(20),
            orderbook_age_ms: Some(10),
            best_price: 100.0,
            worst_price: 100.0,
        }
    }

    fn evidence(
        sample_id: &str,
        price: f64,
        actual_ts_ms: i64,
        timely: bool,
        high_price: f64,
        low_price: f64,
    ) -> SettlementEvidence {
        SettlementEvidence {
            settlement_id: SettlementId::new(SettlementLane::AlphaContext, sample_id).unwrap(),
            aggregate_trade_id: 77,
            source: "AggTradeLast".into(),
            target_ts_ms: 601_000,
            actual_ts_ms,
            price,
            lag_ms: actual_ts_ms.saturating_sub(601_000),
            timely,
            high_price: Some(high_price),
            high_ts_ms: Some(300_000),
            low_price: Some(low_price),
            low_ts_ms: Some(400_000),
        }
    }

    #[test]
    fn alpha_context_schema_versions_expectancy_semantics() {
        assert!(ALPHA_CONTEXT_HEADER.contains("alpha_expectancy_source"));
    }

    #[test]
    fn kernel_adapter_matches_every_legacy_field_for_long_short_and_shadow_contexts() {
        for (direction, selected, settle_price) in [
            (MarketDirection::Long, true, 102.0),
            (MarketDirection::Short, true, 98.0),
            (MarketDirection::Short, false, 101.0),
        ] {
            let sample = pending(direction, selected);
            let evidence = evidence(&sample.sample_id, settle_price, 601_500, true, 103.0, 97.0);
            let root = std::env::temp_dir().join(format!(
                "alpha-context-compat-{}-{}",
                std::process::id(),
                chrono::Utc::now().timestamp_nanos_opt().unwrap_or_default()
            ));
            std::fs::create_dir_all(&root).unwrap();
            let legacy_path = root.join("legacy.csv");
            let retention = crate::storage::StorageRetention {
                max_file_bytes: 1_000_000,
                max_archives: 2,
            };
            let mut legacy_sample = sample.clone();
            update_excursion(&mut legacy_sample, evidence.high_price.unwrap());
            update_excursion(&mut legacy_sample, evidence.low_price.unwrap());
            let legacy = append_settlement(
                &legacy_path,
                &retention,
                &legacy_sample,
                settle_price,
                evidence.actual_ts_ms,
                true,
            )
            .unwrap();
            let legacy_row = std::fs::read_to_string(&legacy_path).unwrap();
            let legacy_fields = crate::storage::csv::parse_line(legacy_row.lines().nth(1).unwrap());

            let kernel =
                resolve_alpha_context_payload(&sample, &evidence).expect("resolve adapter");

            assert_eq!(kernel.fields, legacy_fields);
            assert_eq!(kernel.compatibility, legacy.compatibility);
            assert_eq!(kernel.fields.len(), ALPHA_CONTEXT_HEADER.split(',').count());
            assert_eq!(kernel.compatibility.price, settle_price);
            assert!((kernel.compatibility.mfe_bps.unwrap() - 300.0).abs() < 1e-9);
            assert!((kernel.compatibility.mae_bps.unwrap() + 300.0).abs() < 1e-9);
            assert_eq!(kernel.fields[20], selected.to_string());
            assert_eq!(kernel.fields[22], (!selected).to_string());
            assert_eq!(
                kernel.compatibility.settlement_id,
                SettlementId::new(SettlementLane::AlphaContext, &sample.sample_id).unwrap()
            );
            let _ = std::fs::remove_dir_all(root);
        }
    }

    #[test]
    fn kernel_adapter_matches_legacy_invalid_late_row() {
        let sample = pending(MarketDirection::Long, true);
        let evidence = evidence(&sample.sample_id, 102.0, 607_000, false, 103.0, 97.0);
        let root = std::env::temp_dir().join(format!(
            "alpha-context-late-{}-{}",
            std::process::id(),
            chrono::Utc::now().timestamp_nanos_opt().unwrap_or_default()
        ));
        std::fs::create_dir_all(&root).unwrap();
        let legacy_path = root.join("legacy.csv");
        let retention = crate::storage::StorageRetention {
            max_file_bytes: 1_000_000,
            max_archives: 2,
        };
        let mut legacy_sample = sample.clone();
        update_excursion(&mut legacy_sample, 103.0);
        update_excursion(&mut legacy_sample, 97.0);
        let legacy = append_settlement(
            &legacy_path,
            &retention,
            &legacy_sample,
            evidence.price,
            evidence.actual_ts_ms,
            false,
        )
        .unwrap();
        let legacy_row = std::fs::read_to_string(&legacy_path).unwrap();
        let legacy_fields = crate::storage::csv::parse_line(legacy_row.lines().nth(1).unwrap());

        let kernel = resolve_alpha_context_payload(&sample, &evidence).unwrap();

        assert_eq!(kernel.fields, legacy_fields);
        assert_eq!(kernel.compatibility, legacy.compatibility);
        assert_eq!(kernel.compatibility.outcome, "INVALID_LATE");
        assert_eq!(kernel.fields[27], "");
        assert_eq!(kernel.fields[29], "");
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn alpha_context_delivery_is_shadow_safe_and_restart_idempotent() {
        let root = std::env::temp_dir().join(format!(
            "alpha-context-delivery-{}-{}",
            std::process::id(),
            chrono::Utc::now().timestamp_nanos_opt().unwrap_or_default()
        ));
        std::fs::create_dir_all(&root).unwrap();
        let path = root.join("markouts.csv");
        let shadow_path = root.join("shadow.csv");
        let invalid_path = root.join("invalid-output");
        std::fs::create_dir_all(&invalid_path).unwrap();
        let sample = pending(MarketDirection::Long, true);
        let resolved = resolve_alpha_context_payload(
            &sample,
            &evidence(&sample.sample_id, 102.0, 601_500, true, 103.0, 97.0),
        )
        .unwrap();
        let stored = StoredSettlementResult {
            settlement_id: resolved.compatibility.settlement_id.clone(),
            result_version: "alpha_context_result.v1".into(),
            result_json: serde_json::to_value(&resolved).unwrap(),
            created_at_ms: 601_500,
            acknowledged_at_ms: None,
        };
        let retention = crate::storage::StorageRetention {
            max_file_bytes: 1_000_000,
            max_archives: 2,
        };

        let mut shadow = AlphaContextSettlementAdapter::new(
            shadow_path.clone(),
            retention,
            SettlementLaneMode::Shadow,
        );
        assert!(shadow.deliver(&stored).unwrap().notification.is_none());
        assert!(!shadow_path.exists());

        let mut failing =
            AlphaContextSettlementAdapter::new(invalid_path, retention, SettlementLaneMode::Kernel);
        assert!(failing.deliver(&stored).is_err());

        let mut first =
            AlphaContextSettlementAdapter::new(path.clone(), retention, SettlementLaneMode::Kernel);
        assert!(!first.deliver(&stored).unwrap().already_present);
        let mut restarted =
            AlphaContextSettlementAdapter::new(path.clone(), retention, SettlementLaneMode::Kernel);
        assert!(restarted.deliver(&stored).unwrap().already_present);
        assert_eq!(std::fs::read_to_string(&path).unwrap().lines().count(), 2);

        let draft = task_draft(&sample, 5_000).unwrap();
        assert_eq!(
            draft.trace_id,
            format!("alpha-context:{}", sample.sample_id)
        );
        assert!(draft.track_extrema);
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn a_matched_signal_is_registered_once_until_it_rearms() {
        let key = AlphaSignalKey {
            rule_id: AlphaRuleId::R2sHq,
            direction: MarketDirection::Short,
        };
        let mut active = HashSet::new();

        assert!(register_signal_once(&mut active, key));
        assert!(!register_signal_once(&mut active, key));

        rearm_missing_signals(&mut active, std::iter::empty());
        assert!(register_signal_once(&mut active, key));
    }

    #[test]
    fn pending_msr_signal_blocks_registration_until_ten_minute_horizon() {
        let pending = VecDeque::from([PendingAlphaContext {
            sample_id: "msr-1".into(),
            settlement_price_protocol: crate::event_contract::SETTLEMENT_PRICE_PROTOCOL.into(),
            sample_time: "2026-07-21T00:00:00.000Z".into(),
            sample_ts_ms: 1_000,
            entry_price: 100.0,
            direction: MarketDirection::Long,
            alpha_rule_id: AlphaRuleId::MsrRevLong.to_string(),
            alpha_label: AlphaRuleId::MsrRevLong.label().into(),
            alpha_stage: "Paper".into(),
            alpha_score: 0,
            alpha_expectancy_r: 0.0,
            alpha_win_rate: 0.0,
            alpha_expectancy_source: crate::alpha::metadata::REFERENCE_EXPECTANCY_SOURCE.into(),
            alpha_matched: true,
            alpha_selected: true,
            alpha_execution_allowed: false,
            alpha_shadow_only: true,
            alpha_blockers: String::new(),
            flow_state: String::new(),
            cvd_trend: String::new(),
            depth_pressure: String::new(),
            vp_10m_position: String::new(),
            vp_10m_poc: None,
            vp_10m_delta: None,
            research_action: String::new(),
            research_direction: String::new(),
            research_reason: String::new(),
            pre_strategy_state: String::new(),
            pre_strategy_reason: String::new(),
            data_confidence: String::new(),
            execution_grade: true,
            max_latency_ms: None,
            orderbook_age_ms: None,
            best_price: 100.0,
            worst_price: 100.0,
        }]);
        let key = AlphaSignalKey {
            rule_id: AlphaRuleId::MsrRevLong,
            direction: MarketDirection::Long,
        };

        assert!(has_pending_registration_cooldown(
            &pending,
            key,
            1_000 + HORIZON_SEC * 1_000 - 1,
        ));
        assert!(!has_pending_registration_cooldown(
            &pending,
            key,
            1_000 + HORIZON_SEC * 1_000,
        ));
    }

    #[test]
    fn collector_state_restores_active_signal_keys_alongside_pending_samples() {
        let key = AlphaSignalKey {
            rule_id: AlphaRuleId::R2sStFar,
            direction: MarketDirection::Short,
        };
        let state = PersistedCollectorState {
            pending: VecDeque::new(),
            active_signals: HashSet::from([key]),
        };

        let raw = serde_json::to_string(&state).expect("serialize collector state");
        let restored: PersistedCollectorState =
            serde_json::from_str(&raw).expect("restore collector state");

        assert!(restored.active_signals.contains(&key));
    }

    #[test]
    fn kernel_mode_does_not_restore_or_overwrite_legacy_pending_settlements() {
        let root = std::env::temp_dir().join(format!(
            "alpha-context-lane-mode-{}-{}",
            std::process::id(),
            chrono::Utc::now().timestamp_nanos_opt().unwrap_or_default()
        ));
        std::fs::create_dir_all(&root).unwrap();
        let markouts_path = root.join("markouts.csv");
        let pending_path =
            std::path::PathBuf::from(format!("{}.pending.json", markouts_path.display()));
        let pending_sample = pending(MarketDirection::Long, true);
        persist_collector_state(
            &pending_path,
            &VecDeque::from([pending_sample]),
            &HashSet::new(),
        )
        .unwrap();
        let original = std::fs::read(&pending_path).unwrap();
        let mut config = crate::config::Config::default();
        config.alert.alpha_context_markouts_csv_path = markouts_path.display().to_string();

        config.settlement.lanes.alpha_context = SettlementLaneMode::Legacy;
        assert_eq!(AlphaContextSampleCollector::new(&config).pending.len(), 1);

        config.settlement.lanes.alpha_context = SettlementLaneMode::Shadow;
        assert_eq!(AlphaContextSampleCollector::new(&config).pending.len(), 1);

        config.settlement.lanes.alpha_context = SettlementLaneMode::Kernel;
        assert!(AlphaContextSampleCollector::new(&config).pending.is_empty());
        assert_eq!(std::fs::read(&pending_path).unwrap(), original);
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn directional_markout_uses_alpha_direction() {
        assert!((directional_bps(MarketDirection::Long, 100.0, 101.0) - 100.0).abs() < 1e-9);
        assert!((directional_bps(MarketDirection::Short, 100.0, 99.0) - 100.0).abs() < 1e-9);
        assert!((directional_bps(MarketDirection::Short, 100.0, 101.0) + 100.0).abs() < 1e-9);
    }

    #[test]
    fn pending_excursion_tracks_adverse_and_favorable_prices() {
        let mut pending = PendingAlphaContext {
            sample_id: "x".to_string(),
            settlement_price_protocol: crate::event_contract::SETTLEMENT_PRICE_PROTOCOL.into(),
            sample_time: String::new(),
            sample_ts_ms: 0,
            entry_price: 100.0,
            direction: MarketDirection::Short,
            alpha_rule_id: "R2S-HQ".to_string(),
            alpha_label: "R2S-HQ".to_string(),
            alpha_stage: "Live".to_string(),
            alpha_score: 0,
            alpha_expectancy_r: 0.0,
            alpha_win_rate: 0.0,
            alpha_expectancy_source: crate::alpha::metadata::REFERENCE_EXPECTANCY_SOURCE.into(),
            alpha_matched: true,
            alpha_selected: false,
            alpha_execution_allowed: false,
            alpha_shadow_only: true,
            alpha_blockers: String::new(),
            flow_state: String::new(),
            cvd_trend: String::new(),
            depth_pressure: String::new(),
            vp_10m_position: String::new(),
            vp_10m_poc: None,
            vp_10m_delta: None,
            research_action: String::new(),
            research_direction: String::new(),
            research_reason: String::new(),
            pre_strategy_state: String::new(),
            pre_strategy_reason: String::new(),
            data_confidence: String::new(),
            execution_grade: false,
            max_latency_ms: None,
            orderbook_age_ms: None,
            best_price: 100.0,
            worst_price: 100.0,
        };
        update_excursion(&mut pending, 99.0);
        update_excursion(&mut pending, 101.0);
        assert_eq!(pending.best_price, 99.0);
        assert_eq!(pending.worst_price, 101.0);
    }

    #[test]
    fn pending_alpha_context_exposes_a_research_sample_reference() {
        let pending = PendingAlphaContext {
            sample_id: "alpha-1".into(),
            settlement_price_protocol: crate::event_contract::SETTLEMENT_PRICE_PROTOCOL.into(),
            sample_time: "2026-07-17T00:00:00.000Z".into(),
            sample_ts_ms: 1_000,
            entry_price: 100.0,
            direction: MarketDirection::Short,
            alpha_rule_id: "R2S-HQ".into(),
            alpha_label: "R2S-HQ".into(),
            alpha_stage: "Research".into(),
            alpha_score: 0,
            alpha_expectancy_r: 0.0,
            alpha_win_rate: 0.0,
            alpha_expectancy_source: crate::alpha::metadata::REFERENCE_EXPECTANCY_SOURCE.into(),
            alpha_matched: true,
            alpha_selected: false,
            alpha_execution_allowed: false,
            alpha_shadow_only: true,
            alpha_blockers: String::new(),
            flow_state: "ValidContinuation".into(),
            cvd_trend: "Down".into(),
            depth_pressure: "SellStrengthening".into(),
            vp_10m_position: "InsideValueArea".into(),
            vp_10m_poc: None,
            vp_10m_delta: None,
            research_action: String::new(),
            research_direction: String::new(),
            research_reason: String::new(),
            pre_strategy_state: String::new(),
            pre_strategy_reason: String::new(),
            data_confidence: String::new(),
            execution_grade: true,
            max_latency_ms: None,
            orderbook_age_ms: None,
            best_price: 100.0,
            worst_price: 100.0,
        };

        let sample_ref = research_sample_ref(&pending);
        assert_eq!(sample_ref.source_kind, "alpha");
        assert_eq!(sample_ref.sample_id, "alpha-1");
        assert_eq!(sample_ref.alpha_rule_id, "R2S-HQ");
        assert_eq!(sample_ref.alpha_direction, "Short");
        assert_eq!(sample_ref.flow_state, "ValidContinuation");
        assert_eq!(sample_ref.cvd_trend, "Down");
        assert_eq!(sample_ref.depth_pressure, "SellStrengthening");
        assert_eq!(sample_ref.vp_10m_position, "InsideValueArea");
        assert!(sample_ref.execution_grade);
    }
}
