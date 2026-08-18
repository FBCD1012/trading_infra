use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
};

use anyhow::Context;
use serde::{Deserialize, Serialize};

use crate::{
    alpha::FrozenTenMinuteFairModel,
    config::{
        TenMinuteCandidateMiningConfig, TenMinuteCandidateRejectionConfig,
        TenMinuteCandidateThresholdConfig, TenMinutePricingResearchConfig,
    },
    research::ten_minute_candidates::{
        calibration::{
            CalibrationReadiness, CalibrationRequirements, CalibrationStatus,
            evaluate_calibration_readiness,
        },
        drift::{DriftAssessment, DriftStatus, build_drift_window_summary, update_drift_status},
        features::{
            BASE_SCHEMA_VERSION, CONTEXT_SCHEMA_VERSION, CROSS_MARKET_SCHEMA_VERSION,
            ORDER_BOOK_SCHEMA_VERSION, stable_hash,
        },
        features::{
            CandidateFeature, CandidateObservation, FeatureValue, FrozenFeatureBins,
            calibrate_observation_bins,
        },
        mining::{
            CandidateBlockEvidence, CandidateWindowConfig, CandidateWindowMetric,
            TenMinuteCandidateSignature, build_candidate_window_metrics,
        },
    },
    research::ten_minute_fair_value::{
        FairModelValidationState, FairModelValidationSummary, GamTrainingConfig,
        evaluate_model_validation, observe_future_model_validation, train_fair_model,
        training_row_from_observation,
    },
};

pub const CANDIDATE_STATE_SCHEMA_VERSION: &str = "ten-minute-candidate-state.v6";
const CANDIDATE_ALGORITHM_VERSION: &str = "ten-minute-candidate-miner.v7";
const CANDIDATE_DATA_PROTOCOL_VERSION: &str = "ten-minute-data-protocol.v1";
const SETTLEMENT_DELAY_MS: i64 = 600_000;
const BOOTSTRAP_ITERATIONS: usize = 1_000;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ProcessedCandidateWindow {
    pub window_start_ms: i64,
    pub window_end_ms: i64,
    pub finalized_at_ms: i64,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct CandidateEvidenceAggregate {
    pub observed_windows: usize,
    pub active_windows: usize,
    pub phase_edge_active_windows: usize,
    pub regime_edge_active_windows: usize,
    pub positive_ev_windows: usize,
    pub positive_phase_edge_windows: usize,
    pub positive_regime_edge_windows: usize,
    pub regime_fdr_pass_windows: usize,
    pub samples: usize,
    pub phase_edge_samples: usize,
    pub regime_edge_samples: usize,
    pub wins: usize,
    pub distinct_10m_blocks: usize,
    pub weighted_condition_ev_sum: f64,
    pub weighted_phase_baseline_ev_sum: f64,
    pub weighted_phase_edge_sum: f64,
    pub weighted_regime_baseline_ev_sum: f64,
    pub weighted_regime_edge_sum: f64,
    pub condition_ev_ci_lower_r: Option<f64>,
    pub condition_ev_ci_upper_r: Option<f64>,
    pub phase_edge_ci_lower_r: Option<f64>,
    pub phase_edge_ci_upper_r: Option<f64>,
    pub regime_edge_ci_lower_r: Option<f64>,
    pub regime_edge_ci_upper_r: Option<f64>,
    pub blocks: BTreeMap<i64, CandidateBlockEvidence>,
}

impl CandidateEvidenceAggregate {
    pub fn condition_ev_r(&self) -> f64 {
        weighted_mean(self.weighted_condition_ev_sum, self.samples)
    }

    pub fn phase_baseline_ev_r(&self) -> f64 {
        weighted_mean(self.weighted_phase_baseline_ev_sum, self.phase_edge_samples)
    }

    pub fn edge_vs_phase_r(&self) -> f64 {
        weighted_mean(self.weighted_phase_edge_sum, self.phase_edge_samples)
    }

    pub fn regime_baseline_ev_r(&self) -> f64 {
        weighted_mean(
            self.weighted_regime_baseline_ev_sum,
            self.regime_edge_samples,
        )
    }

    pub fn edge_vs_regime_r(&self) -> f64 {
        weighted_mean(self.weighted_regime_edge_sum, self.regime_edge_samples)
    }

    pub fn positive_ev_window_ratio(&self) -> f64 {
        weighted_mean(self.positive_ev_windows as f64, self.active_windows)
    }

    pub fn positive_phase_edge_window_ratio(&self) -> f64 {
        weighted_mean(
            self.positive_phase_edge_windows as f64,
            self.phase_edge_active_windows,
        )
    }

    pub fn positive_regime_edge_window_ratio(&self) -> f64 {
        weighted_mean(
            self.positive_regime_edge_windows as f64,
            self.regime_edge_active_windows,
        )
    }

    pub fn fdr_pass_window_ratio(&self) -> f64 {
        weighted_mean(
            self.regime_fdr_pass_windows as f64,
            self.regime_edge_active_windows,
        )
    }

    fn observe(&mut self, metric: Option<&CandidateWindowMetric>, max_fdr_q: f64) {
        self.observed_windows += 1;
        let Some(metric) = metric else {
            return;
        };
        self.active_windows += 1;
        self.positive_ev_windows += usize::from(metric.condition_ev_r > 0.0);
        self.samples += metric.samples;
        self.wins += metric.wins;
        self.weighted_condition_ev_sum += metric.condition_ev_r * metric.samples as f64;
        if let (Some(baseline_ev), Some(edge)) =
            (metric.phase_baseline_ev_r, metric.edge_vs_phase_r)
        {
            self.phase_edge_active_windows += 1;
            self.positive_phase_edge_windows += usize::from(edge > 0.0);
            self.phase_edge_samples += metric.samples;
            self.weighted_phase_baseline_ev_sum += baseline_ev * metric.samples as f64;
            self.weighted_phase_edge_sum += edge * metric.samples as f64;
        }
        if let (Some(baseline_ev), Some(edge), Some(q_value)) = (
            metric.regime_baseline_ev_r,
            metric.edge_vs_regime_r,
            metric.regime_fdr_q_value,
        ) {
            self.regime_edge_active_windows += 1;
            self.positive_regime_edge_windows += usize::from(edge > 0.0);
            self.regime_fdr_pass_windows += usize::from(q_value <= max_fdr_q);
            self.regime_edge_samples += metric.samples;
            self.weighted_regime_baseline_ev_sum += baseline_ev * metric.samples as f64;
            self.weighted_regime_edge_sum += edge * metric.samples as f64;
        }
        for block in &metric.blocks {
            let aggregate =
                self.blocks
                    .entry(block.block_start_ms)
                    .or_insert(CandidateBlockEvidence {
                        block_start_ms: block.block_start_ms,
                        samples: 0,
                        wins: 0,
                        condition_payoff_sum_r: 0.0,
                        phase_baseline_samples: 0,
                        phase_baseline_wins: 0,
                        phase_baseline_payoff_sum_r: 0.0,
                        phase_edge_eligible: block.phase_edge_eligible,
                        regime_baseline_samples: 0,
                        regime_baseline_wins: 0,
                        regime_baseline_payoff_sum_r: 0.0,
                        regime_edge_eligible: block.regime_edge_eligible,
                    });
            debug_assert_eq!(aggregate.phase_edge_eligible, block.phase_edge_eligible);
            debug_assert_eq!(aggregate.regime_edge_eligible, block.regime_edge_eligible);
            aggregate.samples += block.samples;
            aggregate.wins += block.wins;
            aggregate.condition_payoff_sum_r += block.condition_payoff_sum_r;
            aggregate.phase_baseline_samples += block.phase_baseline_samples;
            aggregate.phase_baseline_wins += block.phase_baseline_wins;
            aggregate.phase_baseline_payoff_sum_r += block.phase_baseline_payoff_sum_r;
            aggregate.regime_baseline_samples += block.regime_baseline_samples;
            aggregate.regime_baseline_wins += block.regime_baseline_wins;
            aggregate.regime_baseline_payoff_sum_r += block.regime_baseline_payoff_sum_r;
        }
        self.distinct_10m_blocks = self
            .blocks
            .values()
            .filter(|block| block.samples > 0)
            .count();
        self.recompute_confidence_intervals();
    }

    fn recompute_confidence_intervals(&mut self) {
        let condition = self
            .blocks
            .values()
            .filter(|block| block.samples > 0)
            .map(|block| block.condition_payoff_sum_r / block.samples as f64)
            .collect::<Vec<_>>();
        let phase_baseline = self
            .blocks
            .values()
            .filter(|block| block.phase_edge_eligible && block.phase_baseline_samples > 0)
            .map(|block| block.phase_baseline_payoff_sum_r / block.phase_baseline_samples as f64)
            .collect::<Vec<_>>();
        let phase_condition = self
            .blocks
            .values()
            .filter(|block| block.phase_edge_eligible && block.samples > 0)
            .map(|block| block.condition_payoff_sum_r / block.samples as f64)
            .collect::<Vec<_>>();
        let regime_baseline = self
            .blocks
            .values()
            .filter(|block| block.regime_edge_eligible && block.regime_baseline_samples > 0)
            .map(|block| block.regime_baseline_payoff_sum_r / block.regime_baseline_samples as f64)
            .collect::<Vec<_>>();
        let regime_condition = self
            .blocks
            .values()
            .filter(|block| block.regime_edge_eligible && block.samples > 0)
            .map(|block| block.condition_payoff_sum_r / block.samples as f64)
            .collect::<Vec<_>>();
        let (condition_low, condition_high) = bootstrap_mean_ci(&condition);
        let (phase_low, phase_high) = bootstrap_difference_ci(&phase_condition, &phase_baseline);
        let (regime_low, regime_high) =
            bootstrap_difference_ci(&regime_condition, &regime_baseline);
        self.condition_ev_ci_lower_r = condition_low;
        self.condition_ev_ci_upper_r = condition_high;
        self.phase_edge_ci_lower_r = phase_low;
        self.phase_edge_ci_upper_r = phase_high;
        self.regime_edge_ci_lower_r = regime_low;
        self.regime_edge_ci_upper_r = regime_high;
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum CandidateValidationStatus {
    FrozenValidating,
    QualifiedForReview,
    RejectedByEvidence,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CandidateDiscoveryState {
    pub condition_hash: String,
    pub signature: TenMinuteCandidateSignature,
    pub aggregate: CandidateEvidenceAggregate,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FrozenTenMinuteCandidate {
    pub id: String,
    pub condition_hash: String,
    pub signature: TenMinuteCandidateSignature,
    pub frozen_at_ms: i64,
    pub status: CandidateValidationStatus,
    pub discovery_at_freeze: CandidateEvidenceAggregate,
    pub validation: CandidateEvidenceAggregate,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CandidateMiningState {
    pub schema_version: String,
    pub feature_version: String,
    pub protocol_hash: String,
    pub governance_policy_hash: String,
    pub bins: Option<FrozenFeatureBins>,
    pub fair_model: Option<FrozenTenMinuteFairModel>,
    pub fair_model_training_error: Option<String>,
    pub model_validation: FairModelValidationState,
    pub drift: DriftAssessment,
    pub calibration_observations: Vec<CandidateObservation>,
    pub discoveries: BTreeMap<String, CandidateDiscoveryState>,
    pub candidates: BTreeMap<String, FrozenTenMinuteCandidate>,
    pub processed_windows: BTreeMap<String, ProcessedCandidateWindow>,
    pub consumed_event_cluster_ids: BTreeSet<String>,
    pub updated_at_ms: i64,
}

impl Default for CandidateMiningState {
    fn default() -> Self {
        Self {
            schema_version: CANDIDATE_STATE_SCHEMA_VERSION.to_string(),
            feature_version: String::new(),
            protocol_hash: String::new(),
            governance_policy_hash: String::new(),
            bins: None,
            fair_model: None,
            fair_model_training_error: None,
            model_validation: FairModelValidationState::default(),
            drift: DriftAssessment::default(),
            calibration_observations: Vec::new(),
            discoveries: BTreeMap::new(),
            candidates: BTreeMap::new(),
            processed_windows: BTreeMap::new(),
            consumed_event_cluster_ids: BTreeSet::new(),
            updated_at_ms: 0,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CandidateWindowUpdate {
    pub window_id: String,
    pub window_start_ms: i64,
    pub window_end_ms: i64,
    pub finalized_at_ms: i64,
    pub observations: Vec<CandidateObservation>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CandidateInputProtocol {
    pub sample_minutes: Vec<u32>,
    pub max_markout_lag_ms: i64,
    pub sample_capture_max_delay_ms: i64,
    pub settlement_price_protocol: String,
}

impl From<&TenMinutePricingResearchConfig> for CandidateInputProtocol {
    fn from(config: &TenMinutePricingResearchConfig) -> Self {
        Self {
            sample_minutes: config.sample_minutes.clone(),
            max_markout_lag_ms: config.max_markout_lag_ms,
            sample_capture_max_delay_ms: config.sample_capture_max_delay_ms,
            settlement_price_protocol: crate::event_contract::SETTLEMENT_PRICE_PROTOCOL.to_string(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CandidateUpdateReport {
    pub window_id: String,
    pub duplicate_window: bool,
    pub bins_frozen: bool,
    pub calibration_events: usize,
    pub calibration_readiness: CalibrationReadiness,
    pub fair_model_version: Option<String>,
    pub fair_model_training_error: Option<String>,
    pub model_validation: Option<FairModelValidationSummary>,
    pub drift: DriftAssessment,
    pub tested_candidates: usize,
    pub newly_frozen: Vec<String>,
    pub candidate_count: usize,
}

pub fn apply_candidate_window(
    state: &mut CandidateMiningState,
    config: &TenMinuteCandidateMiningConfig,
    input_protocol: &CandidateInputProtocol,
    update: &CandidateWindowUpdate,
) -> anyhow::Result<CandidateUpdateReport> {
    anyhow::ensure!(config.enabled, "ten-minute candidate mining is disabled");
    anyhow::ensure!(
        !config.auto_register_paper && !config.auto_register_live,
        "automatic Paper or Live registration is forbidden"
    );
    anyhow::ensure!(
        update.window_end_ms > update.window_start_ms,
        "candidate window end must be after start"
    );
    anyhow::ensure!(
        update.finalized_at_ms >= update.window_end_ms.saturating_add(SETTLEMENT_DELAY_MS),
        "candidate window cannot finalize before ten-minute markouts are due"
    );
    anyhow::ensure!(
        (0.0..=1.0).contains(&config.max_fdr_q),
        "max_fdr_q must be between zero and one"
    );
    anyhow::ensure!(
        config.max_active_contexts_per_family > 0,
        "max active contexts per family must be positive"
    );
    anyhow::ensure!(
        (0.0..=1.0).contains(&config.min_window_sample_coverage_ratio),
        "minimum window sample coverage must be between zero and one"
    );
    anyhow::ensure!(
        config.calibration_min_events > 0
            && config.model_validation_min_events > 0
            && config.model_validation_min_actionable_events > 0
            && config.drift_window_count > 0,
        "calibration, validation, and drift event/window counts must be positive"
    );
    anyhow::ensure!(
        (0.0..=1.0).contains(&config.model_validation_max_ece),
        "model validation ECE threshold must be between zero and one"
    );
    anyhow::ensure!(
        config.drift_watch_psi.is_finite()
            && config.drift_block_psi.is_finite()
            && config.drift_watch_psi >= 0.0
            && config.drift_block_psi >= config.drift_watch_psi,
        "drift PSI thresholds must be finite, non-negative, and ordered"
    );
    anyhow::ensure!(
        state.schema_version == CANDIDATE_STATE_SCHEMA_VERSION,
        "unsupported ten-minute candidate state schema `{}`",
        state.schema_version
    );
    let protocol_hash = candidate_protocol_hash(config, input_protocol);
    let governance_policy_hash = candidate_governance_policy_hash(config);
    if state.feature_version.is_empty() {
        state.feature_version = config.feature_version.clone();
    }
    if state.protocol_hash.is_empty() {
        state.protocol_hash = protocol_hash.clone();
    }
    if state.governance_policy_hash.is_empty() {
        state.governance_policy_hash = governance_policy_hash.clone();
    }
    anyhow::ensure!(
        state.feature_version == config.feature_version,
        "candidate feature version changed from `{}` to `{}`",
        state.feature_version,
        config.feature_version
    );
    if state.protocol_hash != protocol_hash {
        anyhow::ensure!(
            state.processed_windows.is_empty()
                && state.consumed_event_cluster_ids.is_empty()
                && state.calibration_observations.is_empty()
                && state.discoveries.is_empty()
                && state.candidates.is_empty()
                && state.bins.is_none()
                && state.fair_model.is_none(),
            "candidate statistical protocol changed after data collection; use a new state path"
        );
        state.protocol_hash = protocol_hash.clone();
    }
    if state.governance_policy_hash != governance_policy_hash {
        anyhow::ensure!(
            state.bins.is_none()
                && state.fair_model.is_none()
                && state.model_validation.samples.is_empty()
                && state.drift == DriftAssessment::default()
                && state.discoveries.is_empty()
                && state.candidates.is_empty(),
            "candidate governance protocol changed after evidence was frozen; rebuild governance state from the raw sample CSV"
        );
        state.governance_policy_hash = governance_policy_hash;
    }
    if let Some(processed) = state.processed_windows.get(&update.window_id) {
        anyhow::ensure!(
            processed.window_start_ms == update.window_start_ms
                && processed.window_end_ms == update.window_end_ms,
            "processed candidate window changed boundaries"
        );
        return Ok(CandidateUpdateReport {
            window_id: update.window_id.clone(),
            duplicate_window: true,
            bins_frozen: false,
            calibration_events: state.bins.as_ref().map_or_else(
                || calibration_event_count(&state.calibration_observations),
                |bins| bins.calibration_events,
            ),
            calibration_readiness: calibration_readiness_for_state(state, config),
            fair_model_version: state
                .fair_model
                .as_ref()
                .map(|model| model.model_version.clone()),
            fair_model_training_error: state.fair_model_training_error.clone(),
            model_validation: model_validation_summary_for_state(state, config),
            drift: state.drift.clone(),
            tested_candidates: 0,
            newly_frozen: Vec::new(),
            candidate_count: state.candidates.len(),
        });
    }
    if state.processed_windows.values().any(|processed| {
        processed.window_start_ms == update.window_start_ms
            && processed.window_end_ms == update.window_end_ms
    }) {
        return Ok(CandidateUpdateReport {
            window_id: update.window_id.clone(),
            duplicate_window: true,
            bins_frozen: false,
            calibration_events: state.bins.as_ref().map_or_else(
                || calibration_event_count(&state.calibration_observations),
                |bins| bins.calibration_events,
            ),
            calibration_readiness: calibration_readiness_for_state(state, config),
            fair_model_version: state
                .fair_model
                .as_ref()
                .map(|model| model.model_version.clone()),
            fair_model_training_error: state.fair_model_training_error.clone(),
            model_validation: model_validation_summary_for_state(state, config),
            drift: state.drift.clone(),
            tested_candidates: 0,
            newly_frozen: Vec::new(),
            candidate_count: state.candidates.len(),
        });
    }
    if let Some(latest_end_ms) = state
        .processed_windows
        .values()
        .map(|processed| processed.window_end_ms)
        .max()
    {
        anyhow::ensure!(
            update.window_start_ms >= latest_end_ms,
            "candidate windows must advance strictly after the last processed window"
        );
    }
    anyhow::ensure!(
        update.observations.iter().all(|observation| {
            observation.sample_time_ms >= update.window_start_ms
                && observation.sample_time_ms < update.window_end_ms
                && observation.target_markout_ms > observation.sample_time_ms
                && observation.target_markout_ms <= update.finalized_at_ms
        }),
        "candidate observations fall outside the finalized window"
    );
    let incoming_event_clusters = update
        .observations
        .iter()
        .map(|observation| observation.event_cluster_id.as_str())
        .collect::<BTreeSet<_>>();
    anyhow::ensure!(
        incoming_event_clusters
            .iter()
            .all(|event_cluster_id| !state.consumed_event_cluster_ids.contains(*event_cluster_id)),
        "candidate event cluster was already consumed by an earlier window"
    );
    let (observed_samples, expected_samples) = sample_opportunity_coverage(update, input_protocol)?;
    let coverage = observed_samples as f64 / expected_samples as f64;
    anyhow::ensure!(
        coverage >= config.min_window_sample_coverage_ratio,
        "candidate window sample coverage is incomplete: samples={} expected={} ratio={:.3}",
        observed_samples,
        expected_samples,
        coverage
    );

    if state.bins.is_none() {
        merge_calibration_observations(&mut state.calibration_observations, &update.observations);
        let readiness = evaluate_calibration_readiness(
            &state.calibration_observations,
            calibration_requirements(config),
        );
        let mut bins = (readiness.status == CalibrationStatus::ReadyToFreeze)
            .then(|| {
                calibrate_observation_bins(
                    &state.calibration_observations,
                    config.calibration_min_events,
                    &config.feature_version,
                )
            })
            .flatten();
        let mut fair_model = None;
        if bins.is_some() && config.calibration_min_events >= 10 {
            let training_rows = state
                .calibration_observations
                .iter()
                .map(training_row_from_observation)
                .collect::<Vec<_>>();
            let min_fold_training_events = (config.calibration_min_events / 3).max(1);
            match train_fair_model(
                &training_rows,
                &protocol_hash,
                &GamTrainingConfig {
                    min_training_events: config.calibration_min_events,
                    min_fold_training_events,
                    ..GamTrainingConfig::default()
                },
            ) {
                Ok(model) => {
                    fair_model = Some(model);
                    state.fair_model_training_error = None;
                }
                Err(error) => {
                    state.fair_model_training_error = Some(format!("{error:#}"));
                    bins = None;
                }
            }
        }
        let bins_frozen = bins.is_some();
        let calibration_events = bins.as_ref().map_or_else(
            || calibration_event_count(&state.calibration_observations),
            |bins| bins.calibration_events,
        );
        if let Some(bins) = bins {
            state.bins = Some(bins);
            state.fair_model = fair_model;
            state.model_validation = FairModelValidationState::default();
            state.drift = DriftAssessment::default();
            state.calibration_observations.clear();
            state.fair_model_training_error = None;
        }
        let calibration_readiness = calibration_readiness_for_state(state, config);
        record_processed_window(state, update);
        return Ok(CandidateUpdateReport {
            window_id: update.window_id.clone(),
            duplicate_window: false,
            bins_frozen,
            calibration_events,
            calibration_readiness,
            fair_model_version: state
                .fair_model
                .as_ref()
                .map(|model| model.model_version.clone()),
            fair_model_training_error: state.fair_model_training_error.clone(),
            model_validation: model_validation_summary_for_state(state, config),
            drift: state.drift.clone(),
            tested_candidates: 0,
            newly_frozen: Vec::new(),
            candidate_count: state.candidates.len(),
        });
    }

    let bins = state.bins.clone().context("candidate bins missing")?;
    let drift_window = build_drift_window_summary(&update.window_id, &bins, &update.observations);
    state.drift = update_drift_status(
        &state.drift.recent_windows,
        drift_window,
        config.drift_window_count,
        config.drift_watch_psi,
        config.drift_block_psi,
    );
    if state.drift.status == DriftStatus::Drifted {
        if let Some(model) = state.fair_model.as_mut() {
            model.shadow_actionable = false;
        }
        record_processed_window(state, update);
        return Ok(CandidateUpdateReport {
            window_id: update.window_id.clone(),
            duplicate_window: false,
            bins_frozen: false,
            calibration_events: bins.calibration_events,
            calibration_readiness: calibration_readiness_for_state(state, config),
            fair_model_version: state
                .fair_model
                .as_ref()
                .map(|model| model.model_version.clone()),
            fair_model_training_error: state.fair_model_training_error.clone(),
            model_validation: model_validation_summary_for_state(state, config),
            drift: state.drift.clone(),
            tested_candidates: 0,
            newly_frozen: Vec::new(),
            candidate_count: state.candidates.len(),
        });
    }
    if let Some(model) = state.fair_model.as_mut() {
        observe_future_model_validation(model, &mut state.model_validation, &update.observations)?;
        let validation = evaluate_model_validation(
            &state.model_validation,
            config.model_validation_min_events,
            config.model_validation_min_actionable_events,
            config.model_validation_max_ece,
            state.drift.status,
        );
        model.actionable_sample_minutes = validation.actionable_sample_minutes.clone();
        model.shadow_actionable = validation.shadow_actionable;
    }
    let metrics = build_candidate_window_metrics(
        &update.observations,
        &bins,
        &protocol_hash,
        CandidateWindowConfig {
            max_interaction_order: config.max_interaction_order,
            max_candidates: config.max_candidates_per_window,
            min_samples: 1,
        },
        update.window_start_ms,
        update.window_end_ms,
    )?;

    for metric in &metrics {
        if metric.samples < config.min_samples_per_window {
            continue;
        }
        let condition_hash = metric.signature.condition_hash();
        state
            .discoveries
            .entry(condition_hash.clone())
            .or_insert_with(|| CandidateDiscoveryState {
                condition_hash,
                signature: metric.signature.clone(),
                aggregate: CandidateEvidenceAggregate::default(),
            })
            .aggregate
            .observe(Some(metric), config.max_fdr_q);
    }

    for candidate in state.candidates.values_mut() {
        let metric = metrics
            .iter()
            .find(|metric| metric.signature.condition_hash() == candidate.condition_hash);
        candidate.validation.observe(metric, config.max_fdr_q);
        if candidate.status != CandidateValidationStatus::RejectedByEvidence {
            candidate.status = if rejection_pass(&candidate.validation, &config.rejection) {
                CandidateValidationStatus::RejectedByEvidence
            } else if thresholds_pass(&candidate.validation, &config.review) {
                CandidateValidationStatus::QualifiedForReview
            } else {
                CandidateValidationStatus::FrozenValidating
            };
        }
    }

    let frozen_hashes = state
        .candidates
        .values()
        .map(|candidate| candidate.condition_hash.as_str())
        .collect::<std::collections::BTreeSet<_>>();
    let active_candidates = state
        .candidates
        .values()
        .filter(|candidate| candidate.status != CandidateValidationStatus::RejectedByEvidence)
        .count();
    let available_slots = config
        .max_active_candidates
        .saturating_sub(active_candidates);
    let mut nominations = state
        .discoveries
        .values()
        .filter(|discovery| !frozen_hashes.contains(discovery.condition_hash.as_str()))
        .filter(|discovery| thresholds_pass(&discovery.aggregate, &config.nomination))
        .cloned()
        .collect::<Vec<_>>();
    nominations.sort_by(|left, right| {
        right
            .aggregate
            .regime_edge_ci_lower_r
            .unwrap_or(f64::NEG_INFINITY)
            .total_cmp(
                &left
                    .aggregate
                    .regime_edge_ci_lower_r
                    .unwrap_or(f64::NEG_INFINITY),
            )
            .then_with(|| {
                right
                    .aggregate
                    .edge_vs_regime_r()
                    .total_cmp(&left.aggregate.edge_vs_regime_r())
            })
            .then_with(|| {
                right
                    .aggregate
                    .fdr_pass_window_ratio()
                    .total_cmp(&left.aggregate.fdr_pass_window_ratio())
            })
            .then_with(|| right.aggregate.samples.cmp(&left.aggregate.samples))
            .then_with(|| left.condition_hash.cmp(&right.condition_hash))
    });

    let mut family_counts = BTreeMap::<String, usize>::new();
    for candidate in state
        .candidates
        .values()
        .filter(|candidate| candidate.status != CandidateValidationStatus::RejectedByEvidence)
    {
        *family_counts
            .entry(candidate.signature.family_hash())
            .or_default() += 1;
    }
    let mut newly_frozen = Vec::new();
    for discovery in nominations {
        if newly_frozen.len() >= available_slots {
            break;
        }
        let family_hash = discovery.signature.family_hash();
        let family_count = family_counts.entry(family_hash).or_default();
        if *family_count >= config.max_active_contexts_per_family {
            continue;
        }
        *family_count += 1;
        let id = format!(
            "TMP-AUTO-{}",
            discovery.condition_hash[..12].to_ascii_uppercase()
        );
        state.candidates.insert(
            id.clone(),
            FrozenTenMinuteCandidate {
                id: id.clone(),
                condition_hash: discovery.condition_hash,
                signature: discovery.signature,
                frozen_at_ms: update.window_end_ms,
                status: CandidateValidationStatus::FrozenValidating,
                discovery_at_freeze: discovery.aggregate,
                validation: CandidateEvidenceAggregate::default(),
            },
        );
        newly_frozen.push(id);
    }

    record_processed_window(state, update);
    Ok(CandidateUpdateReport {
        window_id: update.window_id.clone(),
        duplicate_window: false,
        bins_frozen: false,
        calibration_events: bins.calibration_events,
        calibration_readiness: calibration_readiness_for_state(state, config),
        fair_model_version: state
            .fair_model
            .as_ref()
            .map(|model| model.model_version.clone()),
        fair_model_training_error: state.fair_model_training_error.clone(),
        model_validation: model_validation_summary_for_state(state, config),
        drift: state.drift.clone(),
        tested_candidates: metrics.len(),
        newly_frozen,
        candidate_count: state.candidates.len(),
    })
}

pub fn load_candidate_state(path: &Path) -> anyhow::Result<CandidateMiningState> {
    if !path.exists() {
        return Ok(CandidateMiningState::default());
    }
    let bytes = std::fs::read(path)
        .with_context(|| format!("failed to read candidate state {}", path.display()))?;
    let value: serde_json::Value = serde_json::from_slice(&bytes)
        .with_context(|| format!("failed to parse candidate state {}", path.display()))?;
    let schema = value
        .get("schema_version")
        .and_then(serde_json::Value::as_str)
        .unwrap_or("missing");
    anyhow::ensure!(
        schema == CANDIDATE_STATE_SCHEMA_VERSION,
        "unsupported ten-minute candidate state schema `{schema}`"
    );
    serde_json::from_value(value)
        .with_context(|| format!("failed to decode candidate state {}", path.display()))
}

pub fn candidate_protocol_hash(
    config: &TenMinuteCandidateMiningConfig,
    input_protocol: &CandidateInputProtocol,
) -> String {
    let value = serde_json::json!({
        "data_protocol_version": CANDIDATE_DATA_PROTOCOL_VERSION,
        "context_schema": CONTEXT_SCHEMA_VERSION,
        "base_schema": BASE_SCHEMA_VERSION,
        "order_book_schema": ORDER_BOOK_SCHEMA_VERSION,
        "cross_market_schema": CROSS_MARKET_SCHEMA_VERSION,
        "feature_version": config.feature_version,
        "payout_win_r": crate::event_contract::STANDARD_WIN_R,
        "payout_loss_r": crate::event_contract::STANDARD_LOSS_R,
        "sample_minutes": input_protocol.sample_minutes,
        "max_markout_lag_ms": input_protocol.max_markout_lag_ms,
        "sample_capture_max_delay_ms": input_protocol.sample_capture_max_delay_ms,
        "settlement_price_protocol": input_protocol.settlement_price_protocol,
    });
    stable_hash(&value.to_string())
}

pub fn candidate_governance_policy_hash(config: &TenMinuteCandidateMiningConfig) -> String {
    let value = serde_json::json!({
        "algorithm_version": CANDIDATE_ALGORITHM_VERSION,
        "state_schema": CANDIDATE_STATE_SCHEMA_VERSION,
        "calibration_min_events": config.calibration_min_events,
        "calibration_min_span_hours": config.calibration_min_span_hours,
        "calibration_min_events_per_session": config.calibration_min_events_per_session,
        "model_validation_min_events": config.model_validation_min_events,
        "model_validation_max_ece": config.model_validation_max_ece,
        "model_validation_min_actionable_events": config.model_validation_min_actionable_events,
        "drift_window_count": config.drift_window_count,
        "drift_watch_psi": config.drift_watch_psi,
        "drift_block_psi": config.drift_block_psi,
        "max_interaction_order": config.max_interaction_order,
        "max_candidates_per_window": config.max_candidates_per_window,
        "min_samples_per_window": config.min_samples_per_window,
        "min_window_sample_coverage_ratio": config.min_window_sample_coverage_ratio,
        "max_active_candidates": config.max_active_candidates,
        "max_active_contexts_per_family": config.max_active_contexts_per_family,
        "max_fdr_q": config.max_fdr_q,
        "nomination": config.nomination,
        "review": config.review,
        "rejection": config.rejection,
    });
    stable_hash(&value.to_string())
}

pub fn persist_candidate_state_atomic(
    path: &Path,
    state: &CandidateMiningState,
) -> anyhow::Result<()> {
    anyhow::ensure!(
        state.schema_version == CANDIDATE_STATE_SCHEMA_VERSION,
        "refusing to persist unsupported candidate state schema"
    );
    trading_infra::storage::atomic_json::write_pretty_durable(path, state)
}

pub fn persist_candidate_report_atomic<T: Serialize>(
    path: &Path,
    report: &T,
) -> anyhow::Result<()> {
    trading_infra::storage::atomic_json::write_pretty_durable(path, report)
}

pub fn persist_fair_model_atomic(
    path: &Path,
    model: &FrozenTenMinuteFairModel,
) -> anyhow::Result<()> {
    trading_infra::storage::atomic_json::write_pretty_durable(path, model)
}

fn merge_calibration_observations(
    current: &mut Vec<CandidateObservation>,
    incoming: &[CandidateObservation],
) {
    let mut by_sample = current
        .drain(..)
        .map(|observation| (observation.sample_id.clone(), observation))
        .collect::<BTreeMap<_, _>>();
    for observation in incoming {
        by_sample
            .entry(observation.sample_id.clone())
            .or_insert_with(|| observation.clone());
    }
    *current = by_sample.into_values().collect();
}

fn calibration_event_count(observations: &[CandidateObservation]) -> usize {
    observations
        .iter()
        .map(|observation| observation.event_cluster_id.as_str())
        .collect::<std::collections::BTreeSet<_>>()
        .len()
}

fn calibration_requirements(config: &TenMinuteCandidateMiningConfig) -> CalibrationRequirements {
    CalibrationRequirements {
        min_events: config.calibration_min_events,
        min_span_hours: config.calibration_min_span_hours,
        min_events_per_session: config.calibration_min_events_per_session,
    }
}

fn calibration_readiness_for_state(
    state: &CandidateMiningState,
    config: &TenMinuteCandidateMiningConfig,
) -> CalibrationReadiness {
    if let Some(bins) = &state.bins {
        return CalibrationReadiness {
            status: CalibrationStatus::Frozen,
            distinct_events: bins.profile.distinct_events,
            span_hours: bins
                .profile
                .last_event_ms
                .saturating_sub(bins.profile.first_event_ms) as f64
                / 3_600_000.0,
            session_events: bins.profile.session_events.clone(),
            blockers: Vec::new(),
        };
    }
    evaluate_calibration_readiness(
        &state.calibration_observations,
        calibration_requirements(config),
    )
}

fn model_validation_summary_for_state(
    state: &CandidateMiningState,
    config: &TenMinuteCandidateMiningConfig,
) -> Option<FairModelValidationSummary> {
    state.fair_model.as_ref().map(|_| {
        evaluate_model_validation(
            &state.model_validation,
            config.model_validation_min_events,
            config.model_validation_min_actionable_events,
            config.model_validation_max_ece,
            state.drift.status,
        )
    })
}

fn sample_opportunity_coverage(
    update: &CandidateWindowUpdate,
    input_protocol: &CandidateInputProtocol,
) -> anyhow::Result<(usize, usize)> {
    let sample_minutes = input_protocol
        .sample_minutes
        .iter()
        .copied()
        .collect::<BTreeSet<_>>();
    anyhow::ensure!(
        !sample_minutes.is_empty()
            && sample_minutes.len() == input_protocol.sample_minutes.len()
            && sample_minutes.iter().all(|minute| *minute <= 9),
        "candidate input sample minutes must be unique values from zero through nine"
    );
    anyhow::ensure!(
        input_protocol.max_markout_lag_ms >= 0,
        "candidate input markout lag must be non-negative"
    );

    let mut expected = BTreeSet::new();
    let mut event_start_ms =
        update.window_start_ms.div_euclid(SETTLEMENT_DELAY_MS) * SETTLEMENT_DELAY_MS;
    while event_start_ms < update.window_end_ms {
        let target_markout_ms = event_start_ms.saturating_add(SETTLEMENT_DELAY_MS);
        for minute in &sample_minutes {
            let sample_time_ms = event_start_ms.saturating_add(i64::from(*minute) * 60_000);
            if sample_time_ms >= update.window_start_ms && sample_time_ms < update.window_end_ms {
                expected.insert((target_markout_ms, *minute));
            }
        }
        event_start_ms = event_start_ms.saturating_add(SETTLEMENT_DELAY_MS);
    }
    anyhow::ensure!(
        !expected.is_empty(),
        "candidate window contains no expected sample opportunities"
    );

    let mut observed = BTreeSet::new();
    for observation in &update.observations {
        let minute = match observation.values.get(&CandidateFeature::SampleMinute) {
            Some(FeatureValue::Category(value)) => value
                .strip_prefix('M')
                .and_then(|value| value.parse::<u32>().ok()),
            _ => None,
        }
        .context("candidate observation is missing a valid sample minute")?;
        anyhow::ensure!(
            sample_minutes.contains(&minute),
            "candidate observation uses sample minute M{minute} outside the input protocol"
        );
        let key = (observation.target_markout_ms, minute);
        if expected.contains(&key) {
            observed.insert(key);
        }
    }
    Ok((observed.len(), expected.len()))
}

fn record_processed_window(state: &mut CandidateMiningState, update: &CandidateWindowUpdate) {
    state.consumed_event_cluster_ids.extend(
        update
            .observations
            .iter()
            .map(|observation| observation.event_cluster_id.clone()),
    );
    state.processed_windows.insert(
        update.window_id.clone(),
        ProcessedCandidateWindow {
            window_start_ms: update.window_start_ms,
            window_end_ms: update.window_end_ms,
            finalized_at_ms: update.finalized_at_ms,
        },
    );
    state.updated_at_ms = update.finalized_at_ms;
}

fn thresholds_pass(
    aggregate: &CandidateEvidenceAggregate,
    thresholds: &TenMinuteCandidateThresholdConfig,
) -> bool {
    aggregate.active_windows >= thresholds.min_windows
        && aggregate.phase_edge_active_windows >= thresholds.min_windows
        && aggregate.regime_edge_active_windows >= thresholds.min_windows
        && aggregate.distinct_10m_blocks >= thresholds.min_blocks
        && aggregate.samples >= thresholds.min_samples
        && aggregate.positive_ev_window_ratio() >= thresholds.min_positive_ev_window_ratio
        && aggregate.positive_phase_edge_window_ratio() >= thresholds.min_positive_edge_window_ratio
        && aggregate.positive_regime_edge_window_ratio()
            >= thresholds.min_positive_edge_window_ratio
        && aggregate.fdr_pass_window_ratio() >= thresholds.min_fdr_pass_window_ratio
        && aggregate.condition_ev_r() > thresholds.min_condition_ev_r
        && aggregate.edge_vs_phase_r() > 0.0
        && aggregate.edge_vs_regime_r() > thresholds.min_edge_vs_baseline_r
        && (!thresholds.require_positive_ci_lower
            || (aggregate
                .condition_ev_ci_lower_r
                .is_some_and(|value| value > 0.0)
                && aggregate
                    .regime_edge_ci_lower_r
                    .is_some_and(|value| value > 0.0)))
}

fn rejection_pass(
    aggregate: &CandidateEvidenceAggregate,
    rejection: &TenMinuteCandidateRejectionConfig,
) -> bool {
    rejection.enabled
        && aggregate.observed_windows >= rejection.min_observed_windows
        && aggregate.active_windows > 0
        && (aggregate
            .regime_edge_ci_upper_r
            .is_some_and(|value| value <= rejection.max_edge_ci_upper_r)
            || (aggregate.edge_vs_regime_r() <= rejection.max_edge_vs_baseline_r
                && aggregate.positive_regime_edge_window_ratio()
                    <= rejection.max_positive_edge_window_ratio))
}

fn bootstrap_mean_ci(values: &[f64]) -> (Option<f64>, Option<f64>) {
    if values.is_empty() {
        return (None, None);
    }
    if values.len() == 1 {
        return (Some(values[0]), Some(values[0]));
    }
    let mut seed = 0x544d_5043_414e_4431_u64;
    let mut means = Vec::with_capacity(BOOTSTRAP_ITERATIONS);
    for _ in 0..BOOTSTRAP_ITERATIONS {
        let mut sum = 0.0;
        for _ in 0..values.len() {
            seed = seed
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            sum += values[(seed as usize) % values.len()];
        }
        means.push(sum / values.len() as f64);
    }
    means.sort_by(f64::total_cmp);
    let low = means[((means.len() as f64 * 0.025).floor() as usize).min(means.len() - 1)];
    let high = means[((means.len() as f64 * 0.975).floor() as usize).min(means.len() - 1)];
    (Some(low), Some(high))
}

fn bootstrap_difference_ci(condition: &[f64], baseline: &[f64]) -> (Option<f64>, Option<f64>) {
    if condition.is_empty() || baseline.is_empty() {
        return (None, None);
    }
    let mut seed = 0x544d_5045_4447_4532_u64;
    let mut differences = Vec::with_capacity(BOOTSTRAP_ITERATIONS);
    for _ in 0..BOOTSTRAP_ITERATIONS {
        let mut condition_sum = 0.0;
        for _ in 0..condition.len() {
            seed = next_bootstrap_seed(seed);
            condition_sum += condition[(seed as usize) % condition.len()];
        }
        let mut baseline_sum = 0.0;
        for _ in 0..baseline.len() {
            seed = next_bootstrap_seed(seed);
            baseline_sum += baseline[(seed as usize) % baseline.len()];
        }
        differences
            .push(condition_sum / condition.len() as f64 - baseline_sum / baseline.len() as f64);
    }
    differences.sort_by(f64::total_cmp);
    let low = differences
        [((differences.len() as f64 * 0.025).floor() as usize).min(differences.len() - 1)];
    let high = differences
        [((differences.len() as f64 * 0.975).floor() as usize).min(differences.len() - 1)];
    (Some(low), Some(high))
}

fn next_bootstrap_seed(seed: u64) -> u64 {
    seed.wrapping_mul(6_364_136_223_846_793_005)
        .wrapping_add(1_442_695_040_888_963_407)
}

fn weighted_mean(sum: f64, count: usize) -> f64 {
    if count == 0 { 0.0 } else { sum / count as f64 }
}

#[cfg(test)]
mod tests {
    use std::{
        collections::BTreeMap,
        fs,
        time::{SystemTime, UNIX_EPOCH},
    };

    use crate::{
        config::TenMinuteCandidateMiningConfig,
        research::ten_minute_candidates::{
            calibration::CalibrationStatus,
            drift::DriftStatus,
            features::{CandidateFeature, CandidateObservation, FeatureValue},
            mining::CandidateDirection,
            state::{
                CandidateInputProtocol, CandidateMiningState, CandidateValidationStatus,
                CandidateWindowUpdate,
                apply_candidate_window as apply_candidate_window_with_protocol,
                candidate_governance_policy_hash, candidate_protocol_hash, load_candidate_state,
                persist_fair_model_atomic,
            },
        },
    };

    fn observation(event: usize, time_ms: i64, up_win: bool, z: f64) -> CandidateObservation {
        CandidateObservation {
            sample_id: format!("sample-{event}"),
            event_cluster_id: format!("event-{event}"),
            sample_time_ms: time_ms,
            target_markout_ms: (time_ms.div_euclid(600_000) + 1) * 600_000,
            up_win,
            flat: false,
            values: BTreeMap::from([
                (
                    CandidateFeature::SampleMinute,
                    FeatureValue::Category("M0".to_string()),
                ),
                (CandidateFeature::ZToStrike, FeatureValue::Numeric(z)),
            ]),
        }
    }

    fn permissive_config() -> TenMinuteCandidateMiningConfig {
        let mut config = TenMinuteCandidateMiningConfig::default();
        config.calibration_min_events = 3;
        config.calibration_min_span_hours = 0;
        config.calibration_min_events_per_session = 0;
        config.drift_watch_psi = 1.0e9;
        config.drift_block_psi = 1.0e9;
        config.max_fdr_q = 1.0;
        config.min_samples_per_window = 1;
        config.nomination.min_windows = 1;
        config.nomination.min_blocks = 1;
        config.nomination.min_samples = 1;
        config.nomination.min_positive_ev_window_ratio = 0.0;
        config.nomination.min_positive_edge_window_ratio = 0.0;
        config.nomination.min_fdr_pass_window_ratio = 0.0;
        config.nomination.min_condition_ev_r = 0.0;
        config.nomination.min_edge_vs_baseline_r = 0.0;
        config.review.min_windows = 1;
        config.review.min_blocks = 1;
        config.review.min_samples = 1;
        config.review.min_positive_ev_window_ratio = 0.0;
        config.review.min_positive_edge_window_ratio = 0.0;
        config.review.min_fdr_pass_window_ratio = 0.0;
        config.review.min_condition_ev_r = 0.0;
        config.review.min_edge_vs_baseline_r = 0.0;
        config.review.require_positive_ci_lower = false;
        config.rejection.enabled = false;
        config
    }

    fn input_protocol() -> CandidateInputProtocol {
        CandidateInputProtocol {
            sample_minutes: vec![0],
            max_markout_lag_ms: 5_000,
            sample_capture_max_delay_ms: 10_000,
            settlement_price_protocol: crate::event_contract::SETTLEMENT_PRICE_PROTOCOL.to_string(),
        }
    }

    fn apply_candidate_window(
        state: &mut CandidateMiningState,
        config: &TenMinuteCandidateMiningConfig,
        update: &CandidateWindowUpdate,
    ) -> anyhow::Result<super::CandidateUpdateReport> {
        apply_candidate_window_with_protocol(state, config, &input_protocol(), update)
    }

    #[test]
    fn state_does_not_freeze_bins_before_representative_span_gate() {
        let mut config = permissive_config();
        config.calibration_min_span_hours = 72;
        let mut state = CandidateMiningState::default();
        let update = CandidateWindowUpdate {
            window_id: "short-calibration".to_string(),
            window_start_ms: 0,
            window_end_ms: 1_800_000,
            finalized_at_ms: 2_400_000,
            observations: vec![
                observation(1, 0, true, -1.0),
                observation(2, 600_000, false, 0.0),
                observation(3, 1_200_000, true, 1.0),
            ],
        };

        let report = apply_candidate_window(&mut state, &config, &update).expect("update");

        assert_eq!(
            report.calibration_readiness.status,
            CalibrationStatus::Provisional
        );
        assert!(
            report
                .calibration_readiness
                .blockers
                .iter()
                .any(|value| value == "span<72h")
        );
        assert!(!report.bins_frozen);
        assert!(state.bins.is_none());
    }

    #[test]
    fn calibration_window_freezes_bins_without_discovery_evidence() {
        let config = permissive_config();
        let mut state = CandidateMiningState::default();
        let update = CandidateWindowUpdate {
            window_id: "calibration".to_string(),
            window_start_ms: 0,
            window_end_ms: 1_800_000,
            finalized_at_ms: 2_400_000,
            observations: vec![
                observation(1, 0, true, -1.0),
                observation(2, 600_000, false, 0.0),
                observation(3, 1_200_000, true, 1.0),
            ],
        };

        let report = apply_candidate_window(&mut state, &config, &update).expect("update");

        assert!(report.bins_frozen);
        assert!(state.bins.is_some());
        assert!(state.discoveries.is_empty());
        assert!(state.candidates.is_empty());
    }

    #[test]
    fn representative_calibration_freezes_a_versioned_fair_model() {
        let mut config = permissive_config();
        config.calibration_min_events = 12;
        let mut state = CandidateMiningState::default();
        let observations = (0..12)
            .map(|event| {
                let rank = (event * 5) % 12;
                let z = -2.0 + 4.0 * rank as f64 / 11.0;
                observation(event, event as i64 * 600_000, z > 0.0, z)
            })
            .collect::<Vec<_>>();
        let update = CandidateWindowUpdate {
            window_id: "model-calibration".to_string(),
            window_start_ms: 0,
            window_end_ms: 12 * 600_000,
            finalized_at_ms: 13 * 600_000,
            observations,
        };

        let report = apply_candidate_window(&mut state, &config, &update).expect("update");

        let model = state.fair_model.as_ref().expect("frozen fair model");
        assert_eq!(model.protocol_hash, state.protocol_hash);
        assert_eq!(model.training_summary.independent_events, 12);
        assert!(!model.shadow_actionable);
        assert_eq!(
            report.fair_model_version.as_deref(),
            Some(model.model_version.as_str())
        );

        let suffix = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("clock")
            .as_nanos();
        let path = std::env::temp_dir().join(format!(
            "ten-minute-fair-model-{}-{suffix}.json",
            std::process::id()
        ));
        persist_fair_model_atomic(&path, model).expect("persist fair model");
        let restored = crate::alpha::load_frozen_fair_model(&path).expect("load fair model");
        assert_eq!(restored.model_version, model.model_version);
        assert_eq!(restored.protocol_hash, model.protocol_hash);
        assert_eq!(restored.coefficients, model.coefficients);
        fs::remove_file(path).expect("remove fair model");
    }

    #[test]
    fn legacy_candidate_state_is_rejected_without_rewriting_it() {
        let suffix = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("clock")
            .as_nanos();
        let path = std::env::temp_dir().join(format!(
            "ten-minute-candidate-v3-{}-{suffix}.json",
            std::process::id()
        ));
        let legacy = br#"{"schema_version":"ten-minute-candidate-state.v3"}"#;
        fs::write(&path, legacy).expect("write legacy state");

        let error = load_candidate_state(&path).expect_err("v3 state must be rejected");

        assert!(error.to_string().contains("state.v3"));
        assert_eq!(fs::read(&path).expect("read legacy state"), legacy);
        fs::remove_file(path).expect("remove legacy state");
    }

    #[test]
    fn nominated_candidate_validates_only_on_later_window_and_duplicate_is_idempotent() {
        let config = permissive_config();
        let mut state = CandidateMiningState::default();
        apply_candidate_window(
            &mut state,
            &config,
            &CandidateWindowUpdate {
                window_id: "calibration".to_string(),
                window_start_ms: 0,
                window_end_ms: 1_800_000,
                finalized_at_ms: 2_400_000,
                observations: vec![
                    observation(1, 0, true, -1.0),
                    observation(2, 600_000, false, 0.0),
                    observation(3, 1_200_000, true, 1.0),
                ],
            },
        )
        .expect("calibration");
        let discovery = CandidateWindowUpdate {
            window_id: "discovery".to_string(),
            window_start_ms: 2_400_000,
            window_end_ms: 3_600_000,
            finalized_at_ms: 4_200_000,
            observations: vec![
                observation(4, 2_400_001, true, -2.0),
                observation(5, 3_000_000, false, 2.0),
            ],
        };
        let report = apply_candidate_window(&mut state, &config, &discovery).expect("discovery");
        assert!(!report.newly_frozen.is_empty());
        assert!(
            state
                .candidates
                .values()
                .all(|candidate| candidate.validation.samples == 0)
        );

        let duplicate = apply_candidate_window(&mut state, &config, &discovery).expect("duplicate");
        assert!(duplicate.duplicate_window);
        assert!(
            state
                .candidates
                .values()
                .all(|candidate| candidate.validation.samples == 0)
        );

        apply_candidate_window(
            &mut state,
            &config,
            &CandidateWindowUpdate {
                window_id: "validation".to_string(),
                window_start_ms: 3_600_000,
                window_end_ms: 4_800_000,
                finalized_at_ms: 5_400_000,
                observations: vec![
                    observation(6, 3_600_001, true, -2.0),
                    observation(7, 4_200_000, false, 2.0),
                ],
            },
        )
        .expect("validation");
        assert!(
            state
                .candidates
                .values()
                .any(|candidate| candidate.validation.samples > 0)
        );
    }

    #[test]
    fn drifted_window_is_audited_but_does_not_add_discovery_evidence() {
        let mut config = permissive_config();
        config.drift_window_count = 1;
        config.drift_watch_psi = 0.01;
        config.drift_block_psi = 0.01;
        let mut state = CandidateMiningState::default();
        apply_candidate_window(
            &mut state,
            &config,
            &CandidateWindowUpdate {
                window_id: "calibration".to_string(),
                window_start_ms: 0,
                window_end_ms: 1_800_000,
                finalized_at_ms: 2_400_000,
                observations: vec![
                    observation(1, 0, true, -1.0),
                    observation(2, 600_000, false, 0.0),
                    observation(3, 1_200_000, true, 1.0),
                ],
            },
        )
        .expect("calibration");

        let report = apply_candidate_window(
            &mut state,
            &config,
            &CandidateWindowUpdate {
                window_id: "drifted".to_string(),
                window_start_ms: 1_800_000,
                window_end_ms: 3_000_000,
                finalized_at_ms: 3_600_000,
                observations: vec![
                    observation(4, 1_800_001, true, 100.0),
                    observation(5, 2_400_000, false, 100.0),
                ],
            },
        )
        .expect("drifted window");

        assert_eq!(report.drift.status, DriftStatus::Drifted);
        assert_eq!(report.tested_candidates, 0);
        assert!(state.discoveries.is_empty());
        assert!(state.processed_windows.contains_key("drifted"));
    }

    #[test]
    fn automatic_registration_is_rejected() {
        let mut config = permissive_config();
        config.auto_register_live = true;
        let error = apply_candidate_window(
            &mut CandidateMiningState::default(),
            &config,
            &CandidateWindowUpdate {
                window_id: "forbidden".to_string(),
                window_start_ms: 0,
                window_end_ms: 1,
                finalized_at_ms: 600_001,
                observations: Vec::new(),
            },
        )
        .expect_err("auto registration must fail");
        assert!(
            error
                .to_string()
                .contains("automatic Paper or Live registration")
        );
    }

    #[test]
    fn identical_boundaries_with_alias_id_are_idempotent() {
        let config = permissive_config();
        let mut state = CandidateMiningState::default();
        let first = CandidateWindowUpdate {
            window_id: "first".to_string(),
            window_start_ms: 0,
            window_end_ms: 1_800_000,
            finalized_at_ms: 2_400_000,
            observations: vec![
                observation(1, 0, true, -1.0),
                observation(2, 600_000, false, 0.0),
                observation(3, 1_200_000, true, 1.0),
            ],
        };
        apply_candidate_window(&mut state, &config, &first).expect("first window");
        let mut alias = first.clone();
        alias.window_id = "alias".to_string();

        let report = apply_candidate_window(&mut state, &config, &alias).expect("alias window");

        assert!(report.duplicate_window);
        assert_eq!(state.processed_windows.len(), 1);
    }

    #[test]
    fn overlapping_or_out_of_order_window_is_rejected() {
        let config = permissive_config();
        let mut state = CandidateMiningState::default();
        apply_candidate_window(
            &mut state,
            &config,
            &CandidateWindowUpdate {
                window_id: "first".to_string(),
                window_start_ms: 0,
                window_end_ms: 1_800_000,
                finalized_at_ms: 2_400_000,
                observations: vec![
                    observation(1, 0, true, -1.0),
                    observation(2, 600_000, false, 0.0),
                    observation(3, 1_200_000, true, 1.0),
                ],
            },
        )
        .expect("first window");

        let error = apply_candidate_window(
            &mut state,
            &config,
            &CandidateWindowUpdate {
                window_id: "overlap".to_string(),
                window_start_ms: 1_200_000,
                window_end_ms: 3_000_000,
                finalized_at_ms: 3_600_000,
                observations: vec![observation(4, 1_200_000, true, -2.0)],
            },
        )
        .expect_err("overlap must fail");

        assert!(error.to_string().contains("strictly after"));
    }

    #[test]
    fn event_cluster_cannot_be_reused_across_processed_windows() {
        let config = permissive_config();
        let mut state = CandidateMiningState::default();
        apply_candidate_window(
            &mut state,
            &config,
            &CandidateWindowUpdate {
                window_id: "first".to_string(),
                window_start_ms: 0,
                window_end_ms: 1_800_000,
                finalized_at_ms: 2_400_000,
                observations: vec![
                    observation(1, 0, true, -1.0),
                    observation(2, 600_000, false, 0.0),
                    observation(3, 1_200_000, true, 1.0),
                ],
            },
        )
        .expect("first window");
        let mut reused = observation(1, 1_800_000, true, -1.0);
        reused.sample_id = "sample-reused-later".to_string();

        let error = apply_candidate_window(
            &mut state,
            &config,
            &CandidateWindowUpdate {
                window_id: "second".to_string(),
                window_start_ms: 1_800_000,
                window_end_ms: 2_400_000,
                finalized_at_ms: 3_000_000,
                observations: vec![reused],
            },
        )
        .expect_err("an event cluster must belong to only one research window");

        assert!(
            error
                .to_string()
                .contains("event cluster was already consumed")
        );
        assert_eq!(state.processed_windows.len(), 1);
    }

    #[test]
    fn changed_statistical_protocol_cannot_append_to_existing_state() {
        let config = permissive_config();
        let mut state = CandidateMiningState::default();
        apply_candidate_window(
            &mut state,
            &config,
            &CandidateWindowUpdate {
                window_id: "first".to_string(),
                window_start_ms: 0,
                window_end_ms: 1_800_000,
                finalized_at_ms: 2_400_000,
                observations: vec![
                    observation(1, 0, true, -1.0),
                    observation(2, 600_000, false, 0.0),
                    observation(3, 1_200_000, true, 1.0),
                ],
            },
        )
        .expect("first window");
        let mut changed = config.clone();
        changed.max_fdr_q = 0.25;

        let error = apply_candidate_window(
            &mut state,
            &changed,
            &CandidateWindowUpdate {
                window_id: "second".to_string(),
                window_start_ms: 1_800_000,
                window_end_ms: 3_600_000,
                finalized_at_ms: 4_200_000,
                observations: vec![observation(4, 1_800_000, true, -2.0)],
            },
        )
        .expect_err("changed protocol must fail");

        assert!(error.to_string().contains("protocol"));
    }

    #[test]
    fn governance_thresholds_do_not_change_data_protocol_hash() {
        let config = TenMinuteCandidateMiningConfig::default();
        let input = input_protocol();
        let data_hash = candidate_protocol_hash(&config, &input);
        let governance_hash = candidate_governance_policy_hash(&config);
        let mut changed = config.clone();
        changed.calibration_min_events += 100;
        changed.calibration_min_span_hours += 24;
        changed.calibration_min_events_per_session += 20;
        changed.model_validation_min_events += 50;
        changed.model_validation_min_actionable_events += 25;
        changed.model_validation_max_ece = 0.03;
        changed.max_fdr_q = 0.02;

        assert_eq!(candidate_protocol_hash(&changed, &input), data_hash);
        assert_ne!(candidate_governance_policy_hash(&changed), governance_hash);
    }

    #[test]
    fn accumulating_state_adopts_new_governance_without_losing_observations() {
        let mut config = permissive_config();
        config.calibration_min_events = 100;
        let mut state = CandidateMiningState::default();
        apply_candidate_window(
            &mut state,
            &config,
            &CandidateWindowUpdate {
                window_id: "first".to_string(),
                window_start_ms: 0,
                window_end_ms: 1_800_000,
                finalized_at_ms: 2_400_000,
                observations: vec![
                    observation(1, 0, true, -1.0),
                    observation(2, 600_000, false, 0.0),
                    observation(3, 1_200_000, true, 1.0),
                ],
            },
        )
        .expect("first calibration window");
        let original_data_hash = state.protocol_hash.clone();
        let original_governance_hash = state.governance_policy_hash.clone();
        let mut changed = config.clone();
        changed.calibration_min_events = 120;

        apply_candidate_window(
            &mut state,
            &changed,
            &CandidateWindowUpdate {
                window_id: "second".to_string(),
                window_start_ms: 1_800_000,
                window_end_ms: 3_600_000,
                finalized_at_ms: 4_200_000,
                observations: vec![
                    observation(4, 1_800_000, true, -0.5),
                    observation(5, 2_400_000, false, 0.5),
                    observation(6, 3_000_000, true, 1.5),
                ],
            },
        )
        .expect("governance-only change should preserve calibration evidence");

        assert_eq!(state.protocol_hash, original_data_hash);
        assert_ne!(state.governance_policy_hash, original_governance_hash);
        assert_eq!(state.calibration_observations.len(), 6);
    }

    #[test]
    fn changed_upstream_sampling_protocol_cannot_append_to_existing_state() {
        let mut config = permissive_config();
        config.calibration_min_events = 100;
        let mut state = CandidateMiningState::default();
        let first = CandidateWindowUpdate {
            window_id: "first".to_string(),
            window_start_ms: 0,
            window_end_ms: 1_800_000,
            finalized_at_ms: 2_400_000,
            observations: vec![
                observation(1, 0, true, -1.0),
                observation(2, 600_000, false, 0.0),
                observation(3, 1_200_000, true, 1.0),
            ],
        };
        apply_candidate_window_with_protocol(&mut state, &config, &input_protocol(), &first)
            .expect("first window");
        let changed_input = CandidateInputProtocol {
            sample_minutes: vec![0],
            max_markout_lag_ms: 1_000,
            sample_capture_max_delay_ms: 10_000,
            settlement_price_protocol: crate::event_contract::SETTLEMENT_PRICE_PROTOCOL.to_string(),
        };
        let second = CandidateWindowUpdate {
            window_id: "second".to_string(),
            window_start_ms: 1_800_000,
            window_end_ms: 3_600_000,
            finalized_at_ms: 4_200_000,
            observations: vec![
                observation(4, 1_800_000, true, -1.0),
                observation(5, 2_400_000, false, 0.0),
                observation(6, 3_000_000, true, 1.0),
            ],
        };

        let error =
            apply_candidate_window_with_protocol(&mut state, &config, &changed_input, &second)
                .expect_err("changed source protocol must fail");

        assert!(error.to_string().contains("protocol"));
    }

    #[test]
    fn incomplete_window_is_not_persisted_as_processed() {
        let mut config = permissive_config();
        config.calibration_min_events = 100;
        config.min_window_sample_coverage_ratio = 1.0;
        let mut state = CandidateMiningState::default();
        let error = apply_candidate_window(
            &mut state,
            &config,
            &CandidateWindowUpdate {
                window_id: "partial".to_string(),
                window_start_ms: 0,
                window_end_ms: 7_200_000,
                finalized_at_ms: 7_800_000,
                observations: vec![observation(1, 0, true, -1.0)],
            },
        )
        .expect_err("partial window must fail");

        assert!(error.to_string().contains("sample coverage is incomplete"));
        assert!(state.processed_windows.is_empty());
        assert!(state.calibration_observations.is_empty());
    }

    #[test]
    fn shifted_two_hour_window_requires_every_configured_sample_opportunity() {
        let mut config = permissive_config();
        config.calibration_min_events = 100;
        config.min_window_sample_coverage_ratio = 1.0;
        let input = CandidateInputProtocol {
            sample_minutes: vec![0, 3, 5, 8],
            max_markout_lag_ms: 5_000,
            sample_capture_max_delay_ms: 10_000,
            settlement_price_protocol: crate::event_contract::SETTLEMENT_PRICE_PROTOCOL.to_string(),
        };
        let window_start_ms = 60_000;
        let window_end_ms = window_start_ms + 7_200_000;
        let mut observations = Vec::new();
        for event_start_ms in (0..=7_200_000).step_by(600_000) {
            for minute in &input.sample_minutes {
                let sample_time_ms = event_start_ms + i64::from(*minute) * 60_000;
                if sample_time_ms < window_start_ms || sample_time_ms >= window_end_ms {
                    continue;
                }
                let mut row = observation(
                    observations.len(),
                    sample_time_ms,
                    observations.len() % 2 == 0,
                    observations.len() as f64,
                );
                row.target_markout_ms = event_start_ms + 600_000;
                row.values.insert(
                    CandidateFeature::SampleMinute,
                    FeatureValue::Category(format!("M{minute}")),
                );
                observations.push(row);
            }
        }
        assert_eq!(observations.len(), 48);
        let complete = CandidateWindowUpdate {
            window_id: "complete-shifted".to_string(),
            window_start_ms,
            window_end_ms,
            finalized_at_ms: window_end_ms + 600_000,
            observations: observations.clone(),
        };
        apply_candidate_window_with_protocol(
            &mut CandidateMiningState::default(),
            &config,
            &input,
            &complete,
        )
        .expect("all shifted opportunities are complete");

        observations.pop();
        let incomplete = CandidateWindowUpdate {
            window_id: "incomplete-shifted".to_string(),
            observations,
            ..complete
        };
        let error = apply_candidate_window_with_protocol(
            &mut CandidateMiningState::default(),
            &config,
            &input,
            &incomplete,
        )
        .expect_err("one missing phase must reject the whole window");
        assert!(error.to_string().contains("samples=47 expected=48"));
    }

    #[test]
    fn qualified_candidate_is_demoted_when_later_validation_deteriorates() {
        let config = permissive_config();
        let mut state = CandidateMiningState::default();
        apply_candidate_window(
            &mut state,
            &config,
            &CandidateWindowUpdate {
                window_id: "calibration".to_string(),
                window_start_ms: 0,
                window_end_ms: 1_800_000,
                finalized_at_ms: 2_400_000,
                observations: vec![
                    observation(1, 0, true, -1.0),
                    observation(2, 600_000, false, 0.0),
                    observation(3, 1_200_000, true, 1.0),
                ],
            },
        )
        .expect("calibration");
        apply_candidate_window(
            &mut state,
            &config,
            &CandidateWindowUpdate {
                window_id: "discovery".to_string(),
                window_start_ms: 1_800_000,
                window_end_ms: 3_000_000,
                finalized_at_ms: 3_600_000,
                observations: vec![
                    observation(4, 1_800_001, true, -2.0),
                    observation(5, 2_400_000, false, 2.0),
                ],
            },
        )
        .expect("discovery");
        apply_candidate_window(
            &mut state,
            &config,
            &CandidateWindowUpdate {
                window_id: "validation-win".to_string(),
                window_start_ms: 3_000_000,
                window_end_ms: 4_200_000,
                finalized_at_ms: 4_800_000,
                observations: vec![
                    observation(6, 3_000_001, true, -2.0),
                    observation(7, 3_600_000, false, 2.0),
                ],
            },
        )
        .expect("winning validation");
        let candidate_id = state
            .candidates
            .values()
            .find(|candidate| {
                candidate.signature.direction == CandidateDirection::Up
                    && candidate.signature.predicates.len() == 1
                    && candidate.signature.predicates[0].feature == CandidateFeature::ZToStrike
                    && candidate.status == CandidateValidationStatus::QualifiedForReview
            })
            .map(|candidate| candidate.id.clone())
            .expect("qualified low-z up candidate");

        apply_candidate_window(
            &mut state,
            &config,
            &CandidateWindowUpdate {
                window_id: "validation-loss".to_string(),
                window_start_ms: 4_200_000,
                window_end_ms: 5_400_000,
                finalized_at_ms: 6_000_000,
                observations: vec![
                    observation(8, 4_200_001, false, -2.0),
                    observation(9, 4_800_000, true, 2.0),
                ],
            },
        )
        .expect("losing validation");

        assert_eq!(
            state.candidates[&candidate_id].status,
            CandidateValidationStatus::FrozenValidating
        );
    }
}
