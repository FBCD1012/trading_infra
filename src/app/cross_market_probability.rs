use std::{
    collections::{BTreeMap, HashSet, VecDeque},
    fs,
    io::{BufRead, BufReader},
    path::{Path, PathBuf},
};

use chrono::{DateTime, SecondsFormat, Utc};
use serde::{Deserialize, Serialize};
use tracing::warn;

use crate::{
    alpha::{
        ConsensusCalibrationConfig, ConsensusCalibrationObservation, CrossMarketAction,
        CrossMarketDecision, CrossMarketInput, CrossMarketState, CrossMarketThresholds,
        DirectionalContractQuote, FairProbabilityContext, FairProbabilityEstimatorConfig,
        OrderBookEvidence, SettledProbabilityObservation, TargetProbabilityKind,
        TargetProbabilityPoint, build_raw_ten_minute_consensus, calibrate_market_consensus,
        estimate_fair_probability, evaluate_cross_market_probability,
    },
    config::{
        Config, PolymarketAssetConfig, PolymarketContractKind, PolymarketSignalDirection,
        SettlementLaneMode,
    },
    event_contract::{EventContractPayoff, EventOutcome, SETTLEMENT_HORIZON_SECS},
    liquidity::domain::types::{
        CvdTrend, DepthPressure, MultiWindowFlowState, VolumeProfilePosition,
    },
    storage::csv::parse_line,
    types::{MarketDecision, MarketDirection},
};

use super::{
    csv_writer::{CsvHeaderPolicy, append_csv_row, prepare_csv_header},
    polymarket_probability::{LatestQuoteSnapshotV1, LatestQuoteV1, ResolvedAssetsSnapshotV1},
};

pub(super) const SIGNAL_SCHEMA: &str = "cross_market_probability.v2";
pub(super) const SIGNAL_HEADER: &str = "schema_version,signal_id,event_cluster_id,signal_time,target_markout_time,actual_markout_time,settlement_price_source,settlement_price_protocol,lag_ms,timely,outcome,horizon_sec,alpha_rule_id,alpha_direction,state,action,research_direction,entry_price,settle_price,up_win,guidance_win,event_result_r,raw_market_up_probability,calibrated_market_up_probability,market_calibration_samples,fair_up_probability,fair_samples,fair_backoff,edge,expectancy_r,flow_state,cvd_trend,depth_pressure,vp_position,market_regime,execution_grade,terminal_target_count,touch_target_count,terminal_ladder_monotone,nearest_upper_target_probability,nearest_lower_target_probability,blockers";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(super) struct PendingGuidanceSample {
    pub(super) signal_id: String,
    pub(super) event_cluster_id: String,
    pub(super) signal_ts_ms: i64,
    pub(super) horizon_secs: u64,
    pub(super) alpha_rule_id: String,
    pub(super) alpha_direction: MarketDirection,
    pub(super) research_direction: MarketDirection,
    pub(super) entry_price: f64,
    pub(super) state: CrossMarketState,
    pub(super) action: CrossMarketAction,
    pub(super) raw_market_up_probability: f64,
    pub(super) calibrated_market_up_probability: f64,
    pub(super) market_calibration_samples: usize,
    pub(super) fair_up_probability: f64,
    pub(super) fair_samples: usize,
    pub(super) fair_backoff: String,
    pub(super) edge: f64,
    pub(super) expectancy_r: f64,
    pub(super) flow_state: String,
    pub(super) cvd_trend: String,
    pub(super) depth_pressure: String,
    pub(super) vp_position: String,
    pub(super) market_regime: String,
    pub(super) execution_grade: bool,
    pub(super) terminal_target_count: usize,
    pub(super) touch_target_count: usize,
    pub(super) terminal_ladder_monotone: bool,
    pub(super) nearest_upper_target_probability: Option<f64>,
    pub(super) nearest_lower_target_probability: Option<f64>,
    pub(super) blockers: Vec<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub(super) struct CrossMarketProbabilitySettlement {
    pub notification: String,
    pub compatibility: crate::settlement::SettlementCompatibilityContract,
}

pub(super) struct CrossMarketProbabilityCollector {
    enabled: bool,
    config: crate::config::CrossMarketProbabilityConfig,
    latest_quotes_path: PathBuf,
    resolved_assets_path: PathBuf,
    signals_path: PathBuf,
    pending_path: PathBuf,
    pending: VecDeque<PendingGuidanceSample>,
    seen_clusters: HashSet<String>,
    fair_history: Vec<SettledProbabilityObservation>,
    consensus_history: Vec<ConsensusCalibrationObservation>,
    latest_registered_signal_ts_ms: Option<i64>,
    retention: crate::storage::StorageRetention,
    slo_dir: PathBuf,
    last_state: Option<CrossMarketState>,
    mode: SettlementLaneMode,
    applied_history_clusters: HashSet<String>,
}

impl CrossMarketProbabilityCollector {
    pub(super) fn new(config: &Config) -> Self {
        let settings = config.cross_market_probability.clone();
        let mode = config
            .settlement
            .mode(crate::config::SettlementLane::CrossMarketProbability);
        let signals_path = PathBuf::from(&settings.signals_csv_path);
        let settled_ids_before_rotation =
            super::settlement_reconciliation::load_csv_ids(&signals_path, "event_cluster_id")
                .unwrap_or_else(|error| {
                    warn!(
                        "failed to read XPA-10M settlement ids before schema rotation: {error:#}"
                    );
                    HashSet::new()
                });
        if let Err(error) = prepare_csv_header(
            &signals_path,
            SIGNAL_HEADER,
            CsvHeaderPolicy::RotateTimestampedLegacyExtensionOnMismatch,
        ) {
            warn!("failed to prepare XPA-10M signal CSV: {error:#}");
        }
        let pending_path = PathBuf::from(&settings.pending_path);
        let mut pending: VecDeque<PendingGuidanceSample> = if mode == SettlementLaneMode::Kernel {
            VecDeque::new()
        } else {
            load_json_or_default(&pending_path).unwrap_or_else(|error| {
                warn!("failed to restore XPA-10M pending samples: {error:#}");
                VecDeque::new()
            })
        };
        let (mut settled_fair, consensus_history, mut settled_clusters) =
            load_cross_market_history(&signals_path).unwrap_or_else(|error| {
                warn!("failed to restore XPA-10M settled history: {error:#}");
                (Vec::new(), Vec::new(), HashSet::new())
            });
        settled_clusters.extend(settled_ids_before_rotation);
        let restored_pending = pending.len();
        pending.retain(|sample| !settled_clusters.contains(&sample.event_cluster_id));
        if mode != SettlementLaneMode::Kernel
            && pending.len() != restored_pending
            && let Err(error) = persist_json_atomic(&pending_path, &pending)
        {
            warn!("failed to remove already-settled XPA-10M pending samples: {error:#}");
        }
        let latest_registered_signal_ts_ms = settled_fair
            .iter()
            .map(|sample| sample.signal_ts_ms)
            .chain(pending.iter().map(|sample| sample.signal_ts_ms))
            .max();
        if settings.seed_fair_from_alpha_history {
            match load_alpha_fair_history(Path::new(&config.alert.alpha_context_markouts_csv_path))
            {
                Ok(history) => settled_fair.extend(history),
                Err(error) => warn!("failed to seed XPA-10M fair history: {error:#}"),
            }
        }
        let applied_history_clusters = settled_clusters.clone();
        let mut seen_clusters = settled_clusters;
        seen_clusters.extend(pending.iter().map(|sample| sample.event_cluster_id.clone()));
        Self {
            enabled: settings.enabled,
            config: settings,
            latest_quotes_path: PathBuf::from(&config.polymarket.latest_quotes_path),
            resolved_assets_path: PathBuf::from(&config.polymarket.resolved_assets_path),
            signals_path,
            pending_path,
            pending,
            seen_clusters,
            fair_history: settled_fair,
            consensus_history,
            latest_registered_signal_ts_ms,
            retention: crate::storage::StorageRetention {
                max_file_bytes: config.storage.max_file_bytes,
                max_archives: config.storage.max_archives,
            },
            slo_dir: PathBuf::from(&config.slo.artifacts_dir),
            last_state: None,
            mode,
            applied_history_clusters,
        }
    }

    pub(super) fn observe_decision_with_kernel(
        &mut self,
        decision: &MarketDecision,
        kernel: &mut crate::settlement::SettlementKernel,
    ) -> Option<String> {
        self.observe_decision_inner(decision, Some(kernel))
    }

    fn observe_decision_inner(
        &mut self,
        decision: &MarketDecision,
        kernel: Option<&mut crate::settlement::SettlementKernel>,
    ) -> Option<String> {
        if !self.enabled {
            return None;
        }
        let matched_candidate = decision
            .alpha_candidates
            .iter()
            .filter(|candidate| candidate.matched)
            .max_by_key(|candidate| candidate.score);
        let alpha_rule_id = matched_candidate
            .map(|candidate| candidate.rule_id.to_string())
            .unwrap_or_else(|| "XPA-10M".to_string());
        let alpha_direction = matched_candidate
            .map(|candidate| candidate.direction)
            .unwrap_or(decision.direction);
        let liquidity = decision.liquidity_context.as_ref()?;
        let signal_ts_ms = liquidity.generated_at.timestamp_millis();
        if !is_independent_signal(
            self.latest_registered_signal_ts_ms,
            signal_ts_ms,
            SETTLEMENT_HORIZON_SECS,
        ) {
            return None;
        }
        let entry_price = liquidity.snapshot.liquidity_map.current_price;
        if entry_price <= 0.0 {
            return None;
        }
        let assets = self.load_assets()?;
        let quotes = self.load_quotes()?;
        let directional =
            build_directional_quotes(&assets, &quotes, signal_ts_ms, self.config.max_quote_age_ms);
        let targets =
            build_target_points(&assets, &quotes, signal_ts_ms, self.config.max_quote_age_ms);
        let mut raw = build_raw_ten_minute_consensus(
            &directional,
            &targets,
            entry_price,
            self.config.max_spread,
        )?;
        if !raw.terminal_ladder_monotone {
            raw.quality.binary_closed = false;
        }
        let context = probability_context(decision, alpha_rule_id.clone());
        let fair = estimate_fair_probability(
            &self.fair_history,
            &context.fair,
            signal_ts_ms,
            FairProbabilityEstimatorConfig {
                min_independent_samples: self.config.min_fair_independent_samples,
                prior_strength: self.config.fair_prior_strength,
            },
        );
        let calibrated = calibrate_market_consensus(
            raw.raw_up_probability,
            &self.consensus_history,
            signal_ts_ms,
            ConsensusCalibrationConfig {
                min_independent_samples: self.config.min_consensus_independent_samples,
                probability_bin_width: self.config.probability_bin_width,
                prior_strength: self.config.consensus_prior_strength,
            },
        );
        let book = build_order_book_evidence(
            context.execution_grade,
            &context.flow_state,
            &context.cvd_trend,
            &context.depth_pressure,
            context.price_change_60s_bps,
            context.price_change_300s_bps,
        );
        let guidance = evaluate_cross_market_probability(
            &CrossMarketInput {
                market_up_probability: calibrated.calibrated_up_probability,
                market_calibration_ready: calibrated.ready,
                market_probability_change_10s: raw.probability_change_10s,
                market_probability_change_30s: raw.probability_change_30s,
                probability_quality: raw.quality,
                fair_probability: fair.clone(),
                order_book: book,
            },
            CrossMarketThresholds {
                min_fair_probability: self.config.min_fair_probability,
                min_edge: self.config.min_edge,
                min_expectancy_r: self.config.min_expectancy_r,
                extreme_probability: self.config.extreme_probability,
            },
        );
        let event_cluster_id = signal_ts_ms.to_string();
        if !self.seen_clusters.insert(event_cluster_id.clone()) {
            return None;
        }
        let research_direction = if fair.up_probability >= 0.5 {
            MarketDirection::Long
        } else {
            MarketDirection::Short
        };
        let signal_id = format!("{signal_ts_ms}:XPA-10M:{alpha_rule_id}");
        let pending = PendingGuidanceSample {
            signal_id,
            event_cluster_id: event_cluster_id.clone(),
            signal_ts_ms,
            horizon_secs: SETTLEMENT_HORIZON_SECS,
            alpha_rule_id,
            alpha_direction,
            research_direction,
            entry_price,
            state: guidance.state,
            action: guidance.action,
            raw_market_up_probability: raw.raw_up_probability,
            calibrated_market_up_probability: calibrated.calibrated_up_probability,
            market_calibration_samples: calibrated.independent_samples,
            fair_up_probability: fair.up_probability,
            fair_samples: fair.independent_samples,
            fair_backoff: fair.backoff_level.clone(),
            edge: guidance.edge,
            expectancy_r: guidance.expectancy_r,
            flow_state: context.flow_state,
            cvd_trend: context.cvd_trend,
            depth_pressure: context.depth_pressure,
            vp_position: context.vp_position,
            market_regime: context.market_regime,
            execution_grade: context.execution_grade,
            terminal_target_count: raw.terminal_targets.len(),
            touch_target_count: raw.touch_targets.len(),
            terminal_ladder_monotone: raw.terminal_ladder_monotone,
            nearest_upper_target_probability: raw.nearest_upper_target_probability,
            nearest_lower_target_probability: raw.nearest_lower_target_probability,
            blockers: guidance.blockers.clone(),
        };
        if self.mode != SettlementLaneMode::Legacy {
            let Some(kernel) = kernel else {
                self.seen_clusters.remove(&event_cluster_id);
                self.record_failure(
                    "kernel_registration",
                    &anyhow::anyhow!("XPA settlement kernel is required outside legacy mode"),
                );
                return None;
            };
            let draft = match super::cross_market_probability_settlement::task_draft(
                &pending,
                self.config.max_markout_lag_ms,
            ) {
                Ok(draft) => draft,
                Err(error) => {
                    self.seen_clusters.remove(&event_cluster_id);
                    self.record_failure("task_draft", &error);
                    return None;
                }
            };
            if let Err(error) = kernel.register(&draft, signal_ts_ms) {
                self.seen_clusters.remove(&event_cluster_id);
                self.record_failure("kernel_registration", &error);
                return None;
            }
        }
        if self.mode != SettlementLaneMode::Kernel {
            self.pending.push_back(pending);
            if let Err(error) = persist_json_atomic(&self.pending_path, &self.pending) {
                self.pending.pop_back();
                self.seen_clusters.remove(&event_cluster_id);
                self.record_failure("pending_write", &error);
                return None;
            }
        }
        self.latest_registered_signal_ts_ms = Some(signal_ts_ms);
        let changed = self.last_state != Some(guidance.state);
        self.last_state = Some(guidance.state);
        changed.then(|| {
            format_guidance(
                &guidance,
                raw.raw_up_probability,
                &fair,
                calibrated.independent_samples,
            )
        })
    }

    pub(super) fn apply_acknowledged_result(
        &mut self,
        result: &crate::settlement::StoredSettlementResult,
    ) -> anyhow::Result<()> {
        let result = serde_json::from_value::<
            super::cross_market_probability_settlement::CrossMarketProbabilityAdapterResult,
        >(result.result_json.clone())?;
        let Some(event) = result.domain_event else {
            self.record_timeliness_drop();
            return Ok(());
        };
        if self
            .applied_history_clusters
            .insert(event.fair.event_cluster_id.clone())
        {
            self.consensus_history.push(event.consensus);
            self.fair_history.push(event.fair);
        }
        Ok(())
    }

    pub(super) fn observe_agg_trades(
        &mut self,
        trades: &[crate::liquidity::service::contracts::AggTradeSnapshot],
    ) -> Vec<CrossMarketProbabilitySettlement> {
        let mut ordered = trades
            .iter()
            .filter(|trade| trade.price.is_finite() && trade.price > 0.0)
            .collect::<Vec<_>>();
        ordered.sort_by(|left, right| {
            left.ts
                .cmp(&right.ts)
                .then_with(|| left.aggregate_trade_id.cmp(&right.aggregate_trade_id))
        });
        let mut messages = Vec::new();
        for trade in ordered {
            messages.extend(self.observe_price(trade.ts.timestamp_millis(), trade.price));
        }
        messages
    }

    fn observe_price(
        &mut self,
        now_ms: i64,
        settle_price: f64,
    ) -> Vec<CrossMarketProbabilitySettlement> {
        if !self.enabled || self.pending.is_empty() {
            return Vec::new();
        }
        if settle_price <= 0.0 {
            return Vec::new();
        }
        let mut remaining = VecDeque::with_capacity(self.pending.len());
        let mut messages = Vec::new();
        let mut changed = false;
        while let Some(sample) = self.pending.pop_front() {
            let target_ms = sample.signal_ts_ms.saturating_add(
                i64::try_from(sample.horizon_secs)
                    .unwrap_or(i64::MAX)
                    .saturating_mul(1_000),
            );
            if now_ms < target_ms {
                remaining.push_back(sample);
                continue;
            }
            let settlement = classify_guidance_settlement(
                sample.signal_ts_ms,
                sample.horizon_secs,
                now_ms,
                sample.entry_price,
                settle_price,
                sample.research_direction,
                self.config.max_markout_lag_ms,
            );
            if let Err(error) = self.append_settlement(&sample, settlement, settle_price) {
                self.record_failure("settlement_csv", &error);
                remaining.push_back(sample);
                continue;
            }
            changed = true;
            if let (Some(outcome), Some(up_win)) = (settlement.outcome, settlement.up_win)
                && outcome != EventOutcome::Flat
            {
                self.consensus_history
                    .push(ConsensusCalibrationObservation {
                        event_cluster_id: sample.event_cluster_id.clone(),
                        settled_ts_ms: settlement.actual_markout_ts_ms,
                        raw_up_probability: sample.raw_market_up_probability,
                        up_win,
                    });
                self.fair_history.push(SettledProbabilityObservation {
                    event_cluster_id: sample.event_cluster_id.clone(),
                    signal_ts_ms: sample.signal_ts_ms,
                    settled_ts_ms: settlement.actual_markout_ts_ms,
                    up_win,
                    alpha_rule_id: sample.alpha_rule_id.clone(),
                    flow_state: sample.flow_state.clone(),
                    cvd_trend: sample.cvd_trend.clone(),
                    depth_pressure: sample.depth_pressure.clone(),
                    vp_position: sample.vp_position.clone(),
                    market_regime: sample.market_regime.clone(),
                });
            } else {
                self.record_timeliness_drop();
            }
            messages.push(CrossMarketProbabilitySettlement {
                notification: format_settlement_message(
                    sample.action,
                    sample.research_direction,
                    settlement,
                ),
                compatibility: crate::settlement::SettlementCompatibilityContract {
                    settlement_id: crate::settlement::SettlementId::new(
                        crate::config::SettlementLane::CrossMarketProbability,
                        &sample.event_cluster_id,
                    )
                    .expect("XPA event cluster id is a valid settlement key"),
                    price: settle_price,
                    outcome: outcome_label(settlement.outcome).into(),
                    lag_ms: settlement.lag_ms,
                    mfe_bps: None,
                    mae_bps: None,
                },
            });
        }
        self.pending = remaining;
        if changed {
            if let Err(error) = persist_json_atomic(&self.pending_path, &self.pending) {
                self.record_failure("pending_after_settlement", &error);
            }
        }
        messages
    }

    fn load_assets(&self) -> Option<Vec<PolymarketAssetConfig>> {
        let raw = fs::read(&self.resolved_assets_path).ok()?;
        serde_json::from_slice::<ResolvedAssetsSnapshotV1>(&raw)
            .ok()
            .map(|snapshot| snapshot.assets)
    }

    fn load_quotes(&self) -> Option<LatestQuoteSnapshotV1> {
        let raw = fs::read(&self.latest_quotes_path).ok()?;
        serde_json::from_slice(&raw).ok()
    }

    fn append_settlement(
        &self,
        sample: &PendingGuidanceSample,
        settlement: GuidanceSettlement,
        settle_price: f64,
    ) -> anyhow::Result<()> {
        crate::storage::rotate_compressed_if_needed(&self.signals_path, self.retention)?;
        let fields = settlement_fields(sample, settlement, settle_price);
        append_csv_row(
            &self.signals_path,
            SIGNAL_HEADER,
            &fields,
            CsvHeaderPolicy::RotateTimestampedLegacyExtensionOnMismatch,
        )
    }

    fn record_failure(&self, operation: &str, error: &anyhow::Error) {
        warn!("XPA-10M {operation} failed: {error:#}");
        if let Err(slo_error) = crate::slo::append_feed_observation_jsonl(
            &self.slo_dir,
            "cross_market_probability_storage",
            crate::slo::FeedObservation::dropped(1),
        ) {
            warn!("failed to record XPA-10M storage SLO: {slo_error:#}");
        }
    }

    fn record_timeliness_drop(&self) {
        if let Err(error) = crate::slo::append_feed_observation_jsonl(
            &self.slo_dir,
            "cross_market_probability_markout_timeliness",
            crate::slo::FeedObservation::dropped(1),
        ) {
            warn!("failed to record XPA-10M timeliness SLO: {error:#}");
        }
    }
}

fn is_independent_signal(
    last_signal_ts_ms: Option<i64>,
    signal_ts_ms: i64,
    horizon_secs: u64,
) -> bool {
    let Some(last_signal_ts_ms) = last_signal_ts_ms else {
        return true;
    };
    signal_ts_ms.saturating_sub(last_signal_ts_ms)
        >= i64::try_from(horizon_secs)
            .unwrap_or(i64::MAX)
            .saturating_mul(1_000)
}

#[derive(Debug)]
struct RealtimeProbabilityContext {
    fair: FairProbabilityContext,
    flow_state: String,
    cvd_trend: String,
    depth_pressure: String,
    vp_position: String,
    market_regime: String,
    execution_grade: bool,
    price_change_60s_bps: Option<f64>,
    price_change_300s_bps: Option<f64>,
}

fn probability_context(
    decision: &MarketDecision,
    alpha_rule_id: String,
) -> RealtimeProbabilityContext {
    let payload = decision
        .liquidity_context
        .as_ref()
        .map(|snapshot| &snapshot.snapshot);
    let monitor = payload.and_then(|payload| {
        payload
            .liquidity_map
            .monitor
            .as_ref()
            .or(payload.monitor.as_ref())
    });
    let flow = monitor.and_then(|monitor| monitor.trade_flow.as_ref());
    let flow_state = flow
        .map(|flow| flow.multi_window_flow_state)
        .unwrap_or(MultiWindowFlowState::Unavailable);
    let cvd = flow
        .map(|flow| flow.cvd_trend)
        .unwrap_or(CvdTrend::Unavailable);
    let depth = monitor
        .map(|monitor| monitor.depth_pressure)
        .unwrap_or(DepthPressure::Unavailable);
    let vp = monitor
        .and_then(|monitor| {
            monitor
                .volume_profiles
                .iter()
                .find(|profile| profile.window_secs == 600)
                .or_else(|| monitor.volume_profiles.first())
        })
        .map(|profile| profile.current_position)
        .unwrap_or(VolumeProfilePosition::Unknown);
    let market_regime = format!("{:?}", decision.features.market_regime.regime);
    let flow_state = format!("{flow_state:?}");
    let cvd_trend = format!("{cvd:?}");
    let depth_pressure = format!("{depth:?}");
    let vp_position = format!("{vp:?}");
    RealtimeProbabilityContext {
        fair: FairProbabilityContext {
            alpha_rule_id,
            flow_state: flow_state.clone(),
            cvd_trend: cvd_trend.clone(),
            depth_pressure: depth_pressure.clone(),
            vp_position: vp_position.clone(),
            market_regime: market_regime.clone(),
        },
        flow_state,
        cvd_trend,
        depth_pressure,
        vp_position,
        market_regime,
        execution_grade: payload.is_some_and(|payload| {
            payload.is_execution_grade && payload.latency.is_execution_grade
        }),
        price_change_60s_bps: flow.and_then(|flow| flow.price_change_60s_bps),
        price_change_300s_bps: flow.and_then(|flow| {
            flow.flow_windows
                .iter()
                .find(|window| window.window_secs == 300)
                .and_then(|window| window.price_change_bps)
        }),
    }
}

fn load_alpha_fair_history(path: &Path) -> anyhow::Result<Vec<SettledProbabilityObservation>> {
    if !path.exists() {
        return Ok(Vec::new());
    }
    let records = crate::research::alpha_context::load_alpha_context_markouts_csv(path)?;
    Ok(records
        .into_iter()
        .filter(|record| record.horizon_sec == SETTLEMENT_HORIZON_SECS)
        .filter_map(|record| {
            let signal_ts_ms = parse_time_ms(&record.sample_time)?;
            let settlement_horizon_ms = i64::try_from(SETTLEMENT_HORIZON_SECS)
                .unwrap_or(i64::MAX)
                .saturating_mul(1_000);
            let settled_ts_ms = signal_ts_ms
                .saturating_add(settlement_horizon_ms)
                .saturating_add(record.markout_lag_ms.unwrap_or_default().max(0));
            let up_win = if matches!(record.alpha_direction.as_str(), "Long" | "偏多") {
                record.win
            } else if matches!(record.alpha_direction.as_str(), "Short" | "偏空") {
                !record.win
            } else {
                return None;
            };
            Some(SettledProbabilityObservation {
                event_cluster_id: format!(
                    "{}:{}",
                    signal_ts_ms.div_euclid(settlement_horizon_ms),
                    record.alpha_rule_id
                ),
                signal_ts_ms,
                settled_ts_ms,
                up_win,
                alpha_rule_id: record.alpha_rule_id,
                flow_state: record.flow_state,
                cvd_trend: record.cvd_trend,
                depth_pressure: record.depth_pressure,
                vp_position: record.vp_10m_position,
                market_regime: record.pre_strategy_state,
            })
        })
        .collect())
}

type RestoredHistory = (
    Vec<SettledProbabilityObservation>,
    Vec<ConsensusCalibrationObservation>,
    HashSet<String>,
);

fn load_cross_market_history(path: &Path) -> anyhow::Result<RestoredHistory> {
    if !path.exists() {
        return Ok((Vec::new(), Vec::new(), HashSet::new()));
    }
    let file = fs::File::open(path)?;
    let mut lines = BufReader::new(file).lines();
    let Some(header) = lines.next().transpose()? else {
        return Ok((Vec::new(), Vec::new(), HashSet::new()));
    };
    let columns = parse_line(&header);
    let indexes = columns
        .iter()
        .enumerate()
        .map(|(index, name)| (name.as_str(), index))
        .collect::<BTreeMap<_, _>>();
    let mut fair = Vec::new();
    let mut consensus = Vec::new();
    let mut clusters = HashSet::new();
    for line in lines {
        let fields = parse_line(&line?);
        let get = |name: &str| -> Option<&str> {
            indexes
                .get(name)
                .and_then(|index| fields.get(*index))
                .map(String::as_str)
        };
        if get("schema_version") != Some(SIGNAL_SCHEMA)
            || get("settlement_price_source") != Some("AggTradeLast")
            || get("settlement_price_protocol")
                != Some(crate::event_contract::SETTLEMENT_PRICE_PROTOCOL)
            || get("timely") != Some("true")
            || !matches!(get("outcome"), Some("WIN" | "LOSS"))
        {
            continue;
        }
        let Some((cluster, signal_ts_ms, settled_ts_ms, up_win, raw_probability)) = (|| {
            Some((
                get("event_cluster_id")?.to_string(),
                parse_time_ms(get("signal_time")?)?,
                parse_time_ms(get("actual_markout_time")?)?,
                get("up_win")?.parse().ok()?,
                get("raw_market_up_probability")?.parse().ok()?,
            ))
        })() else {
            continue;
        };
        let Some((
            alpha_rule_id,
            flow_state,
            cvd_trend,
            depth_pressure,
            vp_position,
            market_regime,
        )) = (|| {
            Some((
                get("alpha_rule_id")?.to_string(),
                get("flow_state")?.to_string(),
                get("cvd_trend")?.to_string(),
                get("depth_pressure")?.to_string(),
                get("vp_position")?.to_string(),
                get("market_regime")?.to_string(),
            ))
        })()
        else {
            continue;
        };
        clusters.insert(cluster.clone());
        consensus.push(ConsensusCalibrationObservation {
            event_cluster_id: cluster.clone(),
            settled_ts_ms,
            raw_up_probability: raw_probability,
            up_win,
        });
        fair.push(SettledProbabilityObservation {
            event_cluster_id: cluster,
            signal_ts_ms,
            settled_ts_ms,
            up_win,
            alpha_rule_id,
            flow_state,
            cvd_trend,
            depth_pressure,
            vp_position,
            market_regime,
        });
    }
    Ok((fair, consensus, clusters))
}

fn format_guidance(
    decision: &CrossMarketDecision,
    raw_market_up: f64,
    fair: &crate::alpha::ProbabilityEstimate,
    calibration_samples: usize,
) -> String {
    let body = format!(
        "状态={:?} | 指导={:?} | Poly原始多={:.1}% | 公平多={:.1}% | edge={:+.3} | EV={:+.3}R | 校准样本={} | 公平样本={}",
        decision.state,
        decision.action,
        raw_market_up * 100.0,
        fair.up_probability * 100.0,
        decision.edge,
        decision.expectancy_r,
        calibration_samples,
        fair.independent_samples,
    );
    let directional_candidate = decision.edge > 0.0
        && decision.direction.is_some()
        && matches!(
            decision.action,
            CrossMarketAction::Long | CrossMarketAction::Short
        );
    if !directional_candidate {
        return format!("[XPA-10M] {body}");
    }
    format!(
        "+-- [候选信号][XPA-10M] -----------------------------+\n\
         | 指导={:?} | 执行=NO\n\
         | Poly原始多={:.1}% | 公平多={:.1}%\n\
         | edge={:+.3} | EV={:+.3}R\n\
         | 研究指导，不下单\n\
         +----------------------------------------------------+",
        decision.action,
        raw_market_up * 100.0,
        fair.up_probability * 100.0,
        decision.edge,
        decision.expectancy_r,
    )
}

fn parse_time_ms(value: &str) -> Option<i64> {
    DateTime::parse_from_rfc3339(value)
        .ok()
        .map(|time| time.timestamp_millis())
}

fn format_time_ms(value: i64) -> String {
    DateTime::<Utc>::from_timestamp_millis(value)
        .unwrap_or_else(Utc::now)
        .to_rfc3339_opts(SecondsFormat::Millis, true)
}

fn optional_f64(value: Option<f64>) -> String {
    value.map(|value| format!("{value:.8}")).unwrap_or_default()
}

fn persist_json_atomic<T: serde::Serialize>(path: &Path, value: &T) -> anyhow::Result<()> {
    crate::storage::atomic_json::write_pretty(path, value)
}

fn load_json_or_default<T>(path: &Path) -> anyhow::Result<T>
where
    T: serde::de::DeserializeOwned + Default,
{
    match fs::read(path) {
        Ok(raw) => Ok(serde_json::from_slice(&raw)?),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(T::default()),
        Err(error) => Err(error.into()),
    }
}

fn latest_quote_as_of<'a>(
    snapshot: &'a LatestQuoteSnapshotV1,
    asset_id: &str,
    sample_ts_ms: i64,
    max_age_ms: i64,
) -> Option<&'a LatestQuoteV1> {
    snapshot
        .quotes
        .iter()
        .filter(|quote| quote.asset_id == asset_id)
        .filter(|quote| quote.event_at_ms <= sample_ts_ms)
        .filter(|quote| sample_ts_ms.saturating_sub(quote.event_at_ms) <= max_age_ms.max(0))
        .max_by_key(|quote| (quote.event_at_ms, quote.received_at_ms))
}

fn build_directional_quotes(
    assets: &[PolymarketAssetConfig],
    snapshot: &LatestQuoteSnapshotV1,
    sample_ts_ms: i64,
    max_age_ms: i64,
) -> Vec<DirectionalContractQuote> {
    let mut groups =
        BTreeMap::<(String, Option<i64>, Option<u64>), Vec<&PolymarketAssetConfig>>::new();
    for asset in assets.iter().filter(|asset| {
        asset.contract_kind == PolymarketContractKind::Directional
            || asset.supports_direction.is_some()
    }) {
        groups
            .entry((
                asset.market_key.clone(),
                asset.contract_end_time_ms,
                asset.contract_horizon_secs,
            ))
            .or_default()
            .push(asset);
    }
    groups
        .into_values()
        .filter_map(|group| {
            let up_asset = group
                .iter()
                .find(|asset| asset.supports_direction == Some(PolymarketSignalDirection::Long))?;
            let down_asset = group
                .iter()
                .find(|asset| asset.supports_direction == Some(PolymarketSignalDirection::Short))?;
            let up = latest_quote_as_of(snapshot, &up_asset.asset_id, sample_ts_ms, max_age_ms)?;
            let down =
                latest_quote_as_of(snapshot, &down_asset.asset_id, sample_ts_ms, max_age_ms)?;
            let end_ms = up_asset.contract_end_time_ms?;
            let remaining_secs = end_ms.saturating_sub(sample_ts_ms).div_euclid(1_000);
            if remaining_secs <= 0 {
                return None;
            }
            Some(DirectionalContractQuote {
                horizon_secs: up_asset.contract_horizon_secs?,
                remaining_secs,
                up_probability: up.mid_probability?,
                down_probability: down.mid_probability?,
                probability_change_10s: quote_change(snapshot, &up_asset.asset_id, up, 10_000),
                probability_change_30s: quote_change(snapshot, &up_asset.asset_id, up, 30_000),
                fresh: true,
                spread: up.spread?.max(down.spread?),
            })
        })
        .collect()
}

fn build_target_points(
    assets: &[PolymarketAssetConfig],
    snapshot: &LatestQuoteSnapshotV1,
    sample_ts_ms: i64,
    max_age_ms: i64,
) -> Vec<TargetProbabilityPoint> {
    assets
        .iter()
        .filter(|asset| asset.outcome_label.eq_ignore_ascii_case("yes"))
        .filter_map(|asset| {
            let kind = match asset.contract_kind {
                PolymarketContractKind::TerminalAbove => TargetProbabilityKind::TerminalAbove,
                PolymarketContractKind::TerminalBelow => TargetProbabilityKind::TerminalBelow,
                PolymarketContractKind::Touch => TargetProbabilityKind::Touch,
                _ => return None,
            };
            let quote = latest_quote_as_of(snapshot, &asset.asset_id, sample_ts_ms, max_age_ms)?;
            Some(TargetProbabilityPoint {
                kind,
                strike_price: asset.target_price?,
                yes_probability: quote.mid_probability?,
                remaining_secs: asset
                    .contract_end_time_ms?
                    .saturating_sub(sample_ts_ms)
                    .div_euclid(1_000),
            })
        })
        .filter(|point| point.remaining_secs > 0)
        .collect()
}

fn quote_change(
    snapshot: &LatestQuoteSnapshotV1,
    asset_id: &str,
    current: &LatestQuoteV1,
    horizon_ms: i64,
) -> Option<f64> {
    let cutoff = current.event_at_ms.saturating_sub(horizon_ms);
    let previous = snapshot
        .quotes
        .iter()
        .filter(|quote| quote.asset_id == asset_id && quote.event_at_ms <= cutoff)
        .max_by_key(|quote| quote.event_at_ms)?;
    if cutoff.saturating_sub(previous.event_at_ms) > 2_000 {
        return None;
    }
    Some(current.mid_probability? - previous.mid_probability?)
}

fn build_order_book_evidence(
    execution_grade: bool,
    flow_state: &str,
    cvd_trend: &str,
    depth_pressure: &str,
    price_change_60s_bps: Option<f64>,
    price_change_300s_bps: Option<f64>,
) -> OrderBookEvidence {
    let direction = match (cvd_trend, depth_pressure) {
        ("Up", "BuyStrengthening") => MarketDirection::Long,
        ("Down", "SellStrengthening") => MarketDirection::Short,
        _ => MarketDirection::Range,
    };
    let price_60 = price_change_60s_bps.unwrap_or_default();
    let price_300 = price_change_300s_bps.unwrap_or_default();
    let price_aligned = match direction {
        MarketDirection::Long => price_60 > 0.0 && price_300 > 0.0,
        MarketDirection::Short => price_60 < 0.0 && price_300 < 0.0,
        MarketDirection::Range => false,
    };
    let absorption = matches!(flow_state, "AbsorbedFlow" | "AbsorptionConfirmed");
    let late_chase = matches!(flow_state, "LateChaseRisk" | "ExhaustedContinuation");
    let persistent = matches!(flow_state, "ValidContinuation" | "ContinuationFlow")
        && price_aligned
        && !absorption
        && !late_chase;
    OrderBookEvidence {
        execution_grade,
        direction,
        persistent,
        absorption,
        late_chase,
        price_change_bps: price_60,
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct GuidanceSettlement {
    pub(super) target_markout_ts_ms: i64,
    pub(super) actual_markout_ts_ms: i64,
    pub(super) lag_ms: i64,
    pub(super) timely: bool,
    pub(super) outcome: Option<EventOutcome>,
    pub(super) up_win: Option<bool>,
    pub(super) guidance_win: Option<bool>,
    pub(super) event_result_r: Option<f64>,
}

pub(super) fn format_settlement_message(
    _action: CrossMarketAction,
    direction: MarketDirection,
    settlement: GuidanceSettlement,
) -> String {
    if !settlement.timely {
        return format!(
            "[观察结算] XPA-10M | {} | 方向={direction:?} | 结果=INVALID_LATE | lag={}ms",
            format_time_ms(settlement.actual_markout_ts_ms),
            settlement.lag_ms,
        );
    }
    let guidance_win = settlement
        .guidance_win
        .expect("timely XPA settlement has directional outcome");
    let event_result_r = settlement
        .event_result_r
        .expect("timely XPA settlement has event result");
    format!(
        "[观察结算] XPA-10M | {} | 方向={direction:?} | 结果={} | EV结果={:+.1}R | lag={}ms",
        format_time_ms(settlement.actual_markout_ts_ms),
        if guidance_win { "WIN" } else { "LOSS" },
        event_result_r,
        settlement.lag_ms,
    )
}

pub(super) fn classify_guidance_settlement(
    signal_ts_ms: i64,
    horizon_secs: u64,
    actual_markout_ts_ms: i64,
    entry_price: f64,
    settle_price: f64,
    direction: MarketDirection,
    max_lag_ms: i64,
) -> GuidanceSettlement {
    let target_markout_ts_ms = signal_ts_ms.saturating_add(
        i64::try_from(horizon_secs)
            .unwrap_or(i64::MAX)
            .saturating_mul(1_000),
    );
    let lag_ms = actual_markout_ts_ms
        .saturating_sub(target_markout_ts_ms)
        .max(0);
    let timely = actual_markout_ts_ms >= target_markout_ts_ms && lag_ms <= max_lag_ms.max(0);
    let (outcome, up_win, guidance_win, event_result_r) = if timely {
        let up_outcome = crate::event_contract::up_contract_outcome(entry_price, settle_price);
        let directional_outcome =
            crate::event_contract::directional_outcome(direction, entry_price, settle_price);
        (
            Some(up_outcome),
            Some(up_outcome == EventOutcome::Win),
            Some(directional_outcome == EventOutcome::Win),
            Some(EventContractPayoff::standard().realized_r(directional_outcome)),
        )
    } else {
        (None, None, None, None)
    };
    GuidanceSettlement {
        target_markout_ts_ms,
        actual_markout_ts_ms,
        lag_ms,
        timely,
        outcome,
        up_win,
        guidance_win,
        event_result_r,
    }
}

pub(super) fn outcome_label(outcome: Option<EventOutcome>) -> &'static str {
    match outcome {
        Some(EventOutcome::Win) => "WIN",
        Some(EventOutcome::Loss) => "LOSS",
        Some(EventOutcome::Flat) => "FLAT",
        None => "INVALID_LATE",
    }
}

pub(super) fn settlement_fields(
    sample: &PendingGuidanceSample,
    settlement: GuidanceSettlement,
    settle_price: f64,
) -> Vec<String> {
    vec![
        SIGNAL_SCHEMA.into(),
        sample.signal_id.clone(),
        sample.event_cluster_id.clone(),
        format_time_ms(sample.signal_ts_ms),
        format_time_ms(settlement.target_markout_ts_ms),
        format_time_ms(settlement.actual_markout_ts_ms),
        "AggTradeLast".to_string(),
        crate::event_contract::SETTLEMENT_PRICE_PROTOCOL.to_string(),
        settlement.lag_ms.to_string(),
        settlement.timely.to_string(),
        outcome_label(settlement.outcome).to_string(),
        sample.horizon_secs.to_string(),
        sample.alpha_rule_id.clone(),
        format!("{:?}", sample.alpha_direction),
        format!("{:?}", sample.state),
        format!("{:?}", sample.action),
        format!("{:?}", sample.research_direction),
        format!("{:.2}", sample.entry_price),
        format!("{settle_price:.2}"),
        settlement
            .up_win
            .map(|value| value.to_string())
            .unwrap_or_default(),
        settlement
            .guidance_win
            .map(|value| value.to_string())
            .unwrap_or_default(),
        settlement
            .event_result_r
            .map(|value| format!("{value:.6}"))
            .unwrap_or_default(),
        format!("{:.8}", sample.raw_market_up_probability),
        format!("{:.8}", sample.calibrated_market_up_probability),
        sample.market_calibration_samples.to_string(),
        format!("{:.8}", sample.fair_up_probability),
        sample.fair_samples.to_string(),
        sample.fair_backoff.clone(),
        format!("{:.8}", sample.edge),
        format!("{:.8}", sample.expectancy_r),
        sample.flow_state.clone(),
        sample.cvd_trend.clone(),
        sample.depth_pressure.clone(),
        sample.vp_position.clone(),
        sample.market_regime.clone(),
        sample.execution_grade.to_string(),
        sample.terminal_target_count.to_string(),
        sample.touch_target_count.to_string(),
        sample.terminal_ladder_monotone.to_string(),
        optional_f64(sample.nearest_upper_target_probability),
        optional_f64(sample.nearest_lower_target_probability),
        sample.blockers.join(";"),
    ]
}

#[cfg(test)]
mod tests {
    use crate::{
        alpha::{CrossMarketAction, CrossMarketDecision, CrossMarketState, ProbabilityEstimate},
        config::{
            PolymarketAssetConfig, PolymarketContractKind, PolymarketSignalDirection,
            SettlementLane, SettlementLaneMode,
        },
        settlement::{SettlementAdapter, SettlementEvidence, SettlementId, StoredSettlementResult},
        types::MarketDirection,
    };

    use super::{
        PendingGuidanceSample, SIGNAL_HEADER, build_directional_quotes, build_order_book_evidence,
        build_target_points, classify_guidance_settlement, format_guidance,
        format_settlement_message, is_independent_signal, latest_quote_as_of,
        load_cross_market_history, load_json_or_default, persist_json_atomic,
    };
    use crate::app::cross_market_probability_settlement::{
        CrossMarketProbabilitySettlementAdapter, resolve_cross_market_payload, task_draft,
    };
    use crate::app::polymarket_probability::{LatestQuoteSnapshotV1, LatestQuoteV1};

    fn pending_sample(direction: MarketDirection) -> PendingGuidanceSample {
        PendingGuidanceSample {
            signal_id: "1000:XPA-10M:rule-a".into(),
            event_cluster_id: "1000".into(),
            signal_ts_ms: 1_000,
            horizon_secs: 600,
            alpha_rule_id: "rule-a".into(),
            alpha_direction: MarketDirection::Long,
            research_direction: direction,
            entry_price: 63_000.0,
            state: CrossMarketState::ContrarianConfirmed,
            action: match direction {
                MarketDirection::Long => CrossMarketAction::Long,
                MarketDirection::Short => CrossMarketAction::Short,
                MarketDirection::Range => CrossMarketAction::NoTrade,
            },
            raw_market_up_probability: 0.54,
            calibrated_market_up_probability: 0.55,
            market_calibration_samples: 100,
            fair_up_probability: 0.68,
            fair_samples: 120,
            fair_backoff: "exact".into(),
            edge: 0.13,
            expectancy_r: 0.20,
            flow_state: "ValidContinuation".into(),
            cvd_trend: "Up".into(),
            depth_pressure: "BuyStrengthening".into(),
            vp_position: "InsideValueArea".into(),
            market_regime: "Trend".into(),
            execution_grade: true,
            terminal_target_count: 2,
            touch_target_count: 1,
            terminal_ladder_monotone: true,
            nearest_upper_target_probability: Some(0.60),
            nearest_lower_target_probability: Some(0.40),
            blockers: Vec::new(),
        }
    }

    fn evidence(price: f64, actual_ts_ms: i64, timely: bool) -> SettlementEvidence {
        SettlementEvidence {
            settlement_id: SettlementId::new(SettlementLane::CrossMarketProbability, "1000")
                .unwrap(),
            aggregate_trade_id: 7,
            source: "AggTradeLast".into(),
            target_ts_ms: 601_000,
            actual_ts_ms,
            price,
            lag_ms: actual_ts_ms.saturating_sub(601_000),
            timely,
            aggressive_buy: None,
            high_price: None,
            high_ts_ms: None,
            low_price: None,
            low_ts_ms: None,
        }
    }

    fn quote(asset_id: &str, event_at_ms: i64, probability: f64) -> LatestQuoteV1 {
        LatestQuoteV1 {
            asset_id: asset_id.into(),
            label: asset_id.into(),
            market: "condition-1".into(),
            event_at_ms,
            received_at_ms: event_at_ms + 10,
            best_bid: Some(probability - 0.01),
            best_ask: Some(probability + 0.01),
            mid_probability: Some(probability),
            spread: Some(0.02),
            source: "websocket".into(),
        }
    }

    fn fair_probability() -> ProbabilityEstimate {
        ProbabilityEstimate {
            up_probability: 0.68,
            independent_samples: 120,
            effective_samples: 90.0,
            ready: true,
            backoff_level: "exact".into(),
        }
    }

    #[test]
    fn restored_calibration_history_excludes_flat_and_non_strict_settlements() {
        let path = std::env::temp_dir().join(format!(
            "xpa-history-{}-{}.csv",
            std::process::id(),
            chrono::Utc::now().timestamp_nanos_opt().unwrap_or_default()
        ));
        let header = "schema_version,event_cluster_id,signal_time,actual_markout_time,settlement_price_source,settlement_price_protocol,timely,outcome,up_win,raw_market_up_probability,alpha_rule_id,flow_state,cvd_trend,depth_pressure,vp_position,market_regime";
        std::fs::write(
            &path,
            format!(
                "{header}\n\
                 cross_market_probability.v2,win,2026-07-29T00:00:00Z,2026-07-29T00:10:00Z,AggTradeLast,first-post-boundary-agg-trade.v1,true,WIN,true,0.7,XPA,ImpulseOnly,Up,BidStrengthening,InsideValueArea,Trend\n\
                 cross_market_probability.v2,flat,2026-07-29T00:10:00Z,2026-07-29T00:20:00Z,AggTradeLast,first-post-boundary-agg-trade.v1,true,FLAT,false,0.5,XPA,ImpulseOnly,Mixed,Mixed,InsideValueArea,Range\n\
                 cross_market_probability.v2,bad,2026-07-29T00:20:00Z,2026-07-29T00:30:00Z,SnapshotLast,first-post-boundary-agg-trade.v1,true,LOSS,false,0.3,XPA,ImpulseOnly,Down,AskStrengthening,InsideValueArea,Trend\n"
            ),
        )
        .expect("write fixture");

        let (fair, consensus, clusters) =
            load_cross_market_history(&path).expect("restore strict history");
        let _ = std::fs::remove_file(path);

        assert_eq!(fair.len(), 1);
        assert_eq!(consensus.len(), 1);
        assert_eq!(clusters.len(), 1);
        assert!(clusters.contains("win"));
    }

    #[test]
    fn xpa_signal_display_emphasizes_positive_edge_directional_guidance() {
        let decision = CrossMarketDecision {
            state: CrossMarketState::ContrarianConfirmed,
            action: CrossMarketAction::Long,
            direction: Some(MarketDirection::Long),
            directional_market_probability: 0.54,
            directional_fair_probability: 0.68,
            edge: 0.14,
            expectancy_r: 0.224,
            blockers: Vec::new(),
        };

        let text = format_guidance(&decision, 0.54, &fair_probability(), 100);

        assert!(text.starts_with("+-- [候选信号][XPA-10M]"));
        assert!(text.contains("指导=Long | 执行=NO"));
        assert!(text.contains("edge=+0.140 | EV=+0.224R"));
    }

    #[test]
    fn xpa_signal_display_keeps_calibrating_no_trade_compact() {
        let decision = CrossMarketDecision {
            state: CrossMarketState::Calibrating,
            action: CrossMarketAction::NoTrade,
            direction: Some(MarketDirection::Long),
            directional_market_probability: 0.54,
            directional_fair_probability: 0.50,
            edge: 0.0,
            expectancy_r: 0.0,
            blockers: vec!["market_probability_not_calibrated".into()],
        };

        let text = format_guidance(&decision, 0.54, &fair_probability(), 0);

        assert!(text.starts_with("[XPA-10M]"));
        assert!(!text.contains("[候选信号]"));
    }

    #[test]
    fn xpa_signal_display_keeps_all_research_settlements_observational() {
        let win = classify_guidance_settlement(
            1_000,
            600,
            601_100,
            63_000.0,
            63_100.0,
            MarketDirection::Long,
            5_000,
        );
        let loss = classify_guidance_settlement(
            1_000,
            600,
            601_100,
            63_000.0,
            62_900.0,
            MarketDirection::Long,
            5_000,
        );

        let guided_win =
            format_settlement_message(CrossMarketAction::Long, MarketDirection::Long, win);
        let guided_loss =
            format_settlement_message(CrossMarketAction::Long, MarketDirection::Long, loss);
        let no_trade =
            format_settlement_message(CrossMarketAction::NoTrade, MarketDirection::Long, win);

        assert!(guided_win.starts_with("[观察结算]"));
        assert!(guided_win.contains("结果=WIN"));
        assert!(guided_loss.starts_with("[观察结算]"));
        assert!(guided_loss.contains("结果=LOSS"));
        assert!(no_trade.starts_with("[观察结算]"));
    }

    #[test]
    fn latest_quote_is_strictly_as_of_and_age_bounded() {
        let snapshot = LatestQuoteSnapshotV1 {
            schema_version: "polymarket.latest.v2".into(),
            generated_at_ms: 2_100,
            quotes: vec![quote("up", 1_000, 0.60), quote("up", 2_000, 0.70)],
        };

        let selected = latest_quote_as_of(&snapshot, "up", 1_500, 2_000).expect("as-of quote");
        assert_eq!(selected.event_at_ms, 1_000);
        assert!(latest_quote_as_of(&snapshot, "up", 900, 2_000).is_none());
        assert!(latest_quote_as_of(&snapshot, "up", 3_001, 1_000).is_none());
    }

    #[test]
    fn ten_minute_samples_are_spaced_by_horizon_not_wall_clock_bucket() {
        assert!(is_independent_signal(None, 540_000, 600));
        assert!(!is_independent_signal(Some(540_000), 600_000, 600));
        assert!(is_independent_signal(Some(540_000), 1_140_000, 600));
    }

    #[test]
    fn directional_contract_requires_same_market_up_down_pair() {
        let assets = vec![
            PolymarketAssetConfig {
                asset_id: "up".into(),
                market_key: "pair".into(),
                outcome_label: "Up".into(),
                contract_kind: PolymarketContractKind::Directional,
                supports_direction: Some(PolymarketSignalDirection::Long),
                contract_horizon_secs: Some(300),
                contract_end_time_ms: Some(10_000),
                ..PolymarketAssetConfig::default()
            },
            PolymarketAssetConfig {
                asset_id: "down".into(),
                market_key: "pair".into(),
                outcome_label: "Down".into(),
                contract_kind: PolymarketContractKind::Directional,
                supports_direction: Some(PolymarketSignalDirection::Short),
                contract_horizon_secs: Some(300),
                contract_end_time_ms: Some(10_000),
                ..PolymarketAssetConfig::default()
            },
        ];
        let snapshot = LatestQuoteSnapshotV1 {
            schema_version: "polymarket.latest.v2".into(),
            generated_at_ms: 5_000,
            quotes: vec![quote("up", 4_900, 0.64), quote("down", 4_900, 0.34)],
        };

        let pairs = build_directional_quotes(&assets, &snapshot, 5_000, 2_000);

        assert_eq!(pairs.len(), 1);
        assert_eq!(pairs[0].horizon_secs, 300);
        assert_eq!(pairs[0].remaining_secs, 5);
        assert_eq!(pairs[0].up_probability, 0.64);
        assert_eq!(pairs[0].down_probability, 0.34);

        let missing_down = LatestQuoteSnapshotV1 {
            quotes: vec![quote("up", 4_900, 0.64)],
            ..snapshot
        };
        assert!(build_directional_quotes(&assets, &missing_down, 5_000, 2_000).is_empty());
    }

    #[test]
    fn directional_contract_rejects_rest_midpoint_without_executable_spread() {
        let assets = vec![
            PolymarketAssetConfig {
                asset_id: "up".into(),
                market_key: "pair".into(),
                contract_kind: PolymarketContractKind::Directional,
                supports_direction: Some(PolymarketSignalDirection::Long),
                contract_horizon_secs: Some(300),
                contract_end_time_ms: Some(10_000),
                ..PolymarketAssetConfig::default()
            },
            PolymarketAssetConfig {
                asset_id: "down".into(),
                market_key: "pair".into(),
                contract_kind: PolymarketContractKind::Directional,
                supports_direction: Some(PolymarketSignalDirection::Short),
                contract_horizon_secs: Some(300),
                contract_end_time_ms: Some(10_000),
                ..PolymarketAssetConfig::default()
            },
        ];
        let mut up = quote("up", 4_900, 0.64);
        up.best_bid = None;
        up.best_ask = None;
        up.spread = None;
        up.source = "rest_midpoint".into();
        let mut down = quote("down", 4_900, 0.36);
        down.best_bid = None;
        down.best_ask = None;
        down.spread = None;
        down.source = "rest_midpoint".into();
        let snapshot = LatestQuoteSnapshotV1 {
            schema_version: "polymarket.latest.v2".into(),
            generated_at_ms: 5_000,
            quotes: vec![up, down],
        };

        assert!(build_directional_quotes(&assets, &snapshot, 5_000, 2_000).is_empty());
    }

    #[test]
    fn target_points_use_yes_token_and_keep_contract_type() {
        let assets = vec![
            PolymarketAssetConfig {
                asset_id: "target-yes".into(),
                market_key: "target".into(),
                outcome_label: "Yes".into(),
                contract_kind: PolymarketContractKind::TerminalAbove,
                target_price: Some(64_000.0),
                contract_end_time_ms: Some(20_000),
                ..PolymarketAssetConfig::default()
            },
            PolymarketAssetConfig {
                asset_id: "target-no".into(),
                market_key: "target".into(),
                outcome_label: "No".into(),
                contract_kind: PolymarketContractKind::TerminalAbove,
                target_price: Some(64_000.0),
                contract_end_time_ms: Some(20_000),
                ..PolymarketAssetConfig::default()
            },
        ];
        let snapshot = LatestQuoteSnapshotV1 {
            schema_version: "polymarket.latest.v2".into(),
            generated_at_ms: 10_000,
            quotes: vec![
                quote("target-yes", 9_900, 0.48),
                quote("target-no", 9_900, 0.50),
            ],
        };

        let points = build_target_points(&assets, &snapshot, 10_000, 2_000);

        assert_eq!(points.len(), 1);
        assert_eq!(points[0].strike_price, 64_000.0);
        assert_eq!(points[0].yes_probability, 0.48);
        assert_eq!(
            points[0].kind,
            crate::alpha::TargetProbabilityKind::TerminalAbove
        );
    }

    #[test]
    fn book_evidence_requires_persistent_price_cvd_and_depth_alignment() {
        let evidence = build_order_book_evidence(
            true,
            "ValidContinuation",
            "Down",
            "SellStrengthening",
            Some(-3.0),
            Some(-7.0),
        );
        assert_eq!(evidence.direction, MarketDirection::Short);
        assert!(evidence.persistent);
        assert!(!evidence.absorption);

        let absorbed = build_order_book_evidence(
            true,
            "AbsorptionConfirmed",
            "Down",
            "SellStrengthening",
            Some(-3.0),
            Some(-7.0),
        );
        assert!(absorbed.absorption);
        assert!(!absorbed.persistent);
    }

    #[test]
    fn settlement_records_target_actual_lag_and_fixed_payoff() {
        let settlement = classify_guidance_settlement(
            1_000,
            600,
            601_750,
            63_000.0,
            63_100.0,
            MarketDirection::Long,
            5_000,
        );

        assert_eq!(settlement.target_markout_ts_ms, 601_000);
        assert_eq!(settlement.actual_markout_ts_ms, 601_750);
        assert_eq!(settlement.lag_ms, 750);
        assert!(settlement.timely);
        assert_eq!(
            settlement.outcome,
            Some(crate::event_contract::EventOutcome::Win)
        );
        assert_eq!(settlement.up_win, Some(true));
        assert_eq!(settlement.guidance_win, Some(true));
        assert_eq!(settlement.event_result_r, Some(0.8));

        let late_sample = pending_sample(MarketDirection::Short);
        let late = classify_guidance_settlement(
            late_sample.signal_ts_ms,
            late_sample.horizon_secs,
            601_000 + 17_235_411,
            late_sample.entry_price,
            63_100.0,
            late_sample.research_direction,
            5_000,
        );
        assert!(!late.timely);
        assert_eq!(late.outcome, None);
        assert_eq!(late.up_win, None);
        assert_eq!(late.guidance_win, None);
        assert_eq!(late.event_result_r, None);
        let late_message =
            format_settlement_message(late_sample.action, late_sample.research_direction, late);
        assert!(late_message.contains("结果=INVALID_LATE"));
        assert!(!late_message.contains("LOSS"));
        assert!(!late_message.contains("EV结果"));
        let late_fields = super::settlement_fields(&late_sample, late, 63_100.0);
        assert_eq!(late_fields[10], "INVALID_LATE");
        assert_eq!(late_fields[19], "");
        assert_eq!(late_fields[20], "");
        assert_eq!(late_fields[21], "");

        let flat = classify_guidance_settlement(
            1_000,
            600,
            601_000,
            63_000.0,
            63_000.0,
            MarketDirection::Short,
            5_000,
        );
        assert_eq!(
            flat.outcome,
            Some(crate::event_contract::EventOutcome::Flat)
        );
        assert_eq!(flat.up_win, Some(false));
        assert_eq!(flat.guidance_win, Some(false));
        assert_eq!(flat.event_result_r, Some(-1.0));
    }

    #[test]
    fn kernel_adapter_preserves_up_down_flat_late_rows_messages_and_history_eligibility() {
        let draft = task_draft(&pending_sample(MarketDirection::Long), 5_000).unwrap();
        assert_eq!(draft.trace_id, "cross-market-probability:1000");
        assert_eq!(draft.target_ts_ms, 601_000);

        for (direction, settle_price, timely, expected_outcome, history_eligible) in [
            (MarketDirection::Long, 63_100.0, true, "WIN", true),
            (MarketDirection::Short, 62_900.0, true, "LOSS", true),
            (MarketDirection::Long, 63_000.0, true, "FLAT", false),
            (
                MarketDirection::Long,
                63_100.0,
                false,
                "INVALID_LATE",
                false,
            ),
        ] {
            let sample = pending_sample(direction);
            let actual_ts_ms = if timely { 601_500 } else { 607_000 };
            let result = resolve_cross_market_payload(
                &sample,
                &evidence(settle_price, actual_ts_ms, timely),
            )
            .expect("resolve kernel payload");
            let legacy = classify_guidance_settlement(
                sample.signal_ts_ms,
                sample.horizon_secs,
                actual_ts_ms,
                sample.entry_price,
                settle_price,
                sample.research_direction,
                5_000,
            );

            assert_eq!(result.fields.len(), SIGNAL_HEADER.split(',').count());
            assert_eq!(
                result.fields,
                super::settlement_fields(&sample, legacy, settle_price)
            );
            assert_eq!(result.compatibility.outcome, expected_outcome);
            assert_eq!(
                result.notification,
                format_settlement_message(sample.action, sample.research_direction, legacy)
            );
            assert_eq!(result.domain_event.is_some(), history_eligible);
        }
    }

    #[test]
    fn kernel_delivery_is_restart_idempotent_and_keeps_exact_csv_row() {
        let path = std::env::temp_dir().join(format!(
            "xpa-kernel-delivery-{}-{}.csv",
            std::process::id(),
            chrono::Utc::now().timestamp_nanos_opt().unwrap_or_default()
        ));
        let sample = pending_sample(MarketDirection::Long);
        let result =
            resolve_cross_market_payload(&sample, &evidence(63_100.0, 601_500, true)).unwrap();
        let stored = StoredSettlementResult {
            settlement_id: result.compatibility.settlement_id.clone(),
            result_version: "cross_market_probability_result.v1".into(),
            result_json: serde_json::to_value(&result).unwrap(),
            created_at_ms: 601_500,
            acknowledged_at_ms: None,
        };

        let shadow_path = path.with_extension("shadow.csv");
        let mut shadow = CrossMarketProbabilitySettlementAdapter::new(
            shadow_path.clone(),
            SettlementLaneMode::Shadow,
        );
        let shadow_receipt = shadow.deliver(&stored).unwrap();
        assert!(shadow_receipt.notification.is_none());
        assert!(!shadow_path.exists());

        let mut first =
            CrossMarketProbabilitySettlementAdapter::new(path.clone(), SettlementLaneMode::Kernel);
        let first_receipt = first.deliver(&stored).unwrap();
        let mut restarted =
            CrossMarketProbabilitySettlementAdapter::new(path.clone(), SettlementLaneMode::Kernel);
        let second_receipt = restarted.deliver(&stored).unwrap();

        assert!(!first_receipt.already_present);
        assert!(second_receipt.already_present);
        let rows = std::fs::read_to_string(&path).unwrap();
        assert_eq!(rows.lines().count(), 2);
        assert_eq!(rows.lines().nth(1).unwrap(), result.fields.join(","));
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn kernel_mode_uses_durable_tasks_instead_of_restoring_legacy_pending_json() {
        let root = std::env::temp_dir().join(format!(
            "xpa-lane-mode-{}-{}",
            std::process::id(),
            chrono::Utc::now().timestamp_nanos_opt().unwrap_or_default()
        ));
        std::fs::create_dir_all(&root).unwrap();
        let pending_path = root.join("pending.json");
        let signals_path = root.join("signals.csv");
        persist_json_atomic(
            &pending_path,
            &std::collections::VecDeque::from([pending_sample(MarketDirection::Long)]),
        )
        .unwrap();

        let mut config = crate::config::Config::default();
        config.cross_market_probability.pending_path = pending_path.display().to_string();
        config.cross_market_probability.signals_csv_path = signals_path.display().to_string();
        config.cross_market_probability.seed_fair_from_alpha_history = false;

        config.settlement.lanes.cross_market_probability = SettlementLaneMode::Legacy;
        assert_eq!(
            super::CrossMarketProbabilityCollector::new(&config)
                .pending
                .len(),
            1
        );

        config.settlement.lanes.cross_market_probability = SettlementLaneMode::Shadow;
        assert_eq!(
            super::CrossMarketProbabilityCollector::new(&config)
                .pending
                .len(),
            1
        );

        config.settlement.lanes.cross_market_probability = SettlementLaneMode::Kernel;
        assert!(
            super::CrossMarketProbabilityCollector::new(&config)
                .pending
                .is_empty()
        );
        assert!(pending_path.exists());

        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn acknowledged_domain_event_updates_calibration_histories_once() {
        let root = std::env::temp_dir().join(format!(
            "xpa-ack-history-{}-{}",
            std::process::id(),
            chrono::Utc::now().timestamp_nanos_opt().unwrap_or_default()
        ));
        std::fs::create_dir_all(&root).unwrap();
        let mut config = crate::config::Config::default();
        config.cross_market_probability.pending_path =
            root.join("pending.json").display().to_string();
        config.cross_market_probability.signals_csv_path =
            root.join("signals.csv").display().to_string();
        config.cross_market_probability.seed_fair_from_alpha_history = false;
        config.settlement.lanes.cross_market_probability = SettlementLaneMode::Kernel;
        let mut collector = super::CrossMarketProbabilityCollector::new(&config);
        let resolved = resolve_cross_market_payload(
            &pending_sample(MarketDirection::Long),
            &evidence(63_100.0, 601_500, true),
        )
        .unwrap();
        let stored = StoredSettlementResult {
            settlement_id: resolved.compatibility.settlement_id.clone(),
            result_version: "cross_market_probability_result.v1".into(),
            result_json: serde_json::to_value(resolved).unwrap(),
            created_at_ms: 601_500,
            acknowledged_at_ms: Some(601_500),
        };

        collector.apply_acknowledged_result(&stored).unwrap();
        collector.apply_acknowledged_result(&stored).unwrap();

        assert_eq!(collector.consensus_history.len(), 1);
        assert_eq!(collector.fair_history.len(), 1);
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn pending_state_is_written_atomically_and_restored() {
        let path = std::env::temp_dir().join(format!(
            "xpa-pending-{}-{}.json",
            std::process::id(),
            chrono::Utc::now().timestamp_nanos_opt().unwrap_or_default()
        ));
        let temporary = std::path::PathBuf::from(format!("{}.tmp", path.display()));
        let _ = std::fs::remove_file(&path);
        let _ = std::fs::remove_file(&temporary);

        persist_json_atomic(&path, &vec!["pending-a", "pending-b"]).expect("persist pending state");
        let restored: Vec<String> = load_json_or_default(&path).expect("restore pending state");

        assert_eq!(restored, vec!["pending-a", "pending-b"]);
        assert!(!temporary.exists());
        let _ = std::fs::remove_file(path);
    }
}
