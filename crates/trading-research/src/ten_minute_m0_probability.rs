use std::{collections::BTreeSet, path::Path};

use anyhow::{ensure, Context};
use serde::{Deserialize, Serialize};
pub use trading_core::ten_minute_m0_validation::M0ScoredEvent;
use trading_core::{
    logistic_training::{fit_weighted_logistic, LogisticTrainingConfig as GamTrainingConfig},
    oos_kernel::sha256_hex,
    probability_metrics::binary_log_loss,
    ten_minute_context::TenMinutePricingContextV1,
    ten_minute_m0_model::{
        encode_m0_feature_specs, predict_m0_probability, validate_m0_model, FrozenM0Feature,
        FrozenM0ProbabilityModelV1, M0CandidateFamily, M0ModelFeature, M0ModelKind,
        M0ProbabilityInput, M0TrainingSummary,
    },
    ten_minute_m0_probability::{
        build_m0_internal_input, build_m0_poly_input, M0FeatureValue, M0InternalFeature,
        M0InternalInput, M0Lead5mFeature, M0Lead5mInput, M0PolyFeature, M0PolyInput,
        PolyEligibility,
    },
};
pub use trading_infra::ten_minute_m0_artifact::load_m0_model;

use crate::{
    ten_minute_m0_dataset::M0CoreRowV1, ten_minute_pricing::LoadedTenMinutePricingMarkouts,
};

const TEN_MINUTE_MS: i64 = 600_000;
const MINUTE_MS: i64 = 60_000;

const CORE_INTERNAL_FEATURES: [M0InternalFeature; 11] = [
    M0InternalFeature::ZToStrike,
    M0InternalFeature::RemainingVolatilityBps,
    M0InternalFeature::Return60sBps,
    M0InternalFeature::Return180sBps,
    M0InternalFeature::Return600sBps,
    M0InternalFeature::SpotPerpLeadBps,
    M0InternalFeature::MicropriceOffsetBps,
    M0InternalFeature::DepthImbalanceL5,
    M0InternalFeature::FlowImbalance60s,
    M0InternalFeature::FlowDecayScore,
    M0InternalFeature::AbsorptionScore,
];

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct M0TrainingRow {
    pub event_cluster_id: String,
    pub sample_time_ms: i64,
    pub target_ms: i64,
    pub sample_minute: u32,
    pub internal: M0InternalInput,
    pub poly: Option<M0PolyInput>,
    pub lead5m: Option<M0Lead5mInput>,
    pub raw_structural_up_probability: f64,
    pub actual_up: f64,
    pub flat: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct M0TrainingConfig {
    pub train_fraction: f64,
    pub calibration_fraction: f64,
    pub min_training_events: usize,
    pub min_calibration_events: usize,
    pub min_sealed_oos_events: usize,
    pub optimizer: GamTrainingConfig,
}

impl Default for M0TrainingConfig {
    fn default() -> Self {
        Self {
            train_fraction: 0.60,
            calibration_fraction: 0.20,
            min_training_events: 600,
            min_calibration_events: 200,
            min_sealed_oos_events: 200,
            optimizer: GamTrainingConfig::default(),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct M0ChronologicalSplit {
    pub train: Vec<M0TrainingRow>,
    pub calibration: Vec<M0TrainingRow>,
    pub sealed_oos: Vec<M0TrainingRow>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct M0TrainingResult {
    pub internal_model: Option<FrozenM0ProbabilityModelV1>,
    pub poly_model: Option<FrozenM0ProbabilityModelV1>,
    pub internal_candidate_audits: Vec<M0CandidateAudit>,
    pub poly_candidate_audits: Vec<M0CandidateAudit>,
    pub internal_training_oof: Vec<M0ScoredEvent>,
    pub poly_training_oof: Vec<M0ScoredEvent>,
    pub internal_sealed_oos: Vec<M0ScoredEvent>,
    pub poly_sealed_oos: Vec<M0ScoredEvent>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct M0CandidateMetrics {
    pub events: usize,
    pub brier: Option<f64>,
    pub log_loss: Option<f64>,
    pub constant_brier: Option<f64>,
    pub constant_log_loss: Option<f64>,
    pub raw_structural_brier: Option<f64>,
    pub raw_structural_log_loss: Option<f64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct M0CandidateAudit {
    pub family: M0CandidateFamily,
    pub encoded_width: usize,
    pub oof_events: usize,
    pub platt_slope: Option<f64>,
    pub model_version: Option<String>,
    pub selection_metrics: M0CandidateMetrics,
    pub blockers: Vec<String>,
}

#[derive(Debug)]
struct M0ChannelSelection {
    model: Option<FrozenM0ProbabilityModelV1>,
    audits: Vec<M0CandidateAudit>,
    training_oof: Vec<M0ScoredEvent>,
    selection: Vec<M0ScoredEvent>,
    sealed_oos: Vec<M0ScoredEvent>,
}

#[derive(Debug, Clone, PartialEq)]
pub(super) struct M0FixedChannelTraining {
    pub model: Option<FrozenM0ProbabilityModelV1>,
    pub audits: Vec<M0CandidateAudit>,
    pub training_oof: Vec<M0ScoredEvent>,
    pub selection: Vec<M0ScoredEvent>,
    pub historical_holdout: Vec<M0ScoredEvent>,
}

pub fn training_rows_from_dataset(
    dataset: &M0Dataset,
    poly_quote_max_age_ms: i64,
) -> anyhow::Result<Vec<M0TrainingRow>> {
    let mut rows = Vec::with_capacity(dataset.events.len());
    for event in &dataset.events {
        let internal = build_m0_internal_input(&event.feature_context).with_context(|| {
            format!(
                "failed to build Internal M0 input for {}",
                event.event_cluster_id
            )
        })?;
        let poly = match build_m0_poly_input(&event.feature_context, poly_quote_max_age_ms)? {
            PolyEligibility::Available(input) => Some(input),
            PolyEligibility::Unavailable { .. } => None,
        };
        let raw_structural_up_probability = event
            .raw_structural_up_probability
            .filter(|value| value.is_finite() && (0.0..=1.0).contains(value))
            .context("M0 event is missing raw structural probability")?;
        rows.push(M0TrainingRow {
            event_cluster_id: event.event_cluster_id.clone(),
            sample_time_ms: event.sample_time_ms,
            target_ms: event.target_markout_ms,
            sample_minute: event.sample_minute,
            internal,
            poly,
            lead5m: None,
            raw_structural_up_probability,
            actual_up: f64::from(!event.flat && event.up_win),
            flat: event.flat,
        });
    }
    Ok(rows)
}

pub fn training_rows_from_core_rows(
    core: &[M0CoreRowV1],
    poly_quote_max_age_ms: i64,
) -> anyhow::Result<Vec<M0TrainingRow>> {
    core.iter()
        .map(|row| {
            let internal = build_m0_internal_input(&row.feature_context).with_context(|| {
                format!(
                    "failed to build canonical Internal M0 input for {}",
                    row.event_cluster_id
                )
            })?;
            let poly = match build_m0_poly_input(&row.feature_context, poly_quote_max_age_ms)? {
                PolyEligibility::Available(input) => Some(input),
                PolyEligibility::Unavailable { .. } => None,
            };
            Ok(M0TrainingRow {
                event_cluster_id: row.event_cluster_id.clone(),
                sample_time_ms: row.sample_time_ms,
                target_ms: row.target_ms,
                sample_minute: 0,
                internal,
                poly,
                lead5m: None,
                raw_structural_up_probability: row.raw_structural_up_probability,
                actual_up: row.actual_up,
                flat: row.flat,
            })
        })
        .collect()
}

pub fn chronological_m0_split(
    rows: &[M0TrainingRow],
    config: &M0TrainingConfig,
) -> anyhow::Result<M0ChronologicalSplit> {
    validate_training_config(config)?;
    ensure!(
        rows.iter().all(valid_training_row),
        "M0 training rows contain a non-M0, invalid, or inconsistent row"
    );
    let mut ordered = rows.to_vec();
    ordered.sort_by(|left, right| {
        left.target_ms
            .cmp(&right.target_ms)
            .then_with(|| left.event_cluster_id.cmp(&right.event_cluster_id))
    });
    let unique_events = ordered
        .iter()
        .map(|row| row.event_cluster_id.as_str())
        .collect::<BTreeSet<_>>();
    ensure!(
        unique_events.len() == ordered.len(),
        "M0 training rows contain duplicate event clusters"
    );
    ensure!(
        ordered
            .windows(2)
            .all(|pair| pair[0].target_ms < pair[1].target_ms),
        "M0 event targets are not strictly chronological"
    );

    let train_end = ((ordered.len() as f64) * config.train_fraction).floor() as usize;
    let calibration_count = ((ordered.len() as f64) * config.calibration_fraction).floor() as usize;
    let calibration_end = train_end.saturating_add(calibration_count);
    ensure!(
        train_end >= config.min_training_events
            && calibration_count >= config.min_calibration_events
            && ordered.len().saturating_sub(calibration_end) >= config.min_sealed_oos_events,
        "M0 chronological cohort is below train/calibration/sealed OOS minimums"
    );
    ensure!(
        calibration_end < ordered.len(),
        "M0 sealed OOS cohort is empty"
    );
    let train = ordered[..train_end].to_vec();
    let calibration = ordered[train_end..calibration_end].to_vec();
    let sealed_oos = ordered[calibration_end..].to_vec();
    ensure!(
        train
            .last()
            .is_some_and(|last| last.target_ms < calibration[0].target_ms)
            && calibration
                .last()
                .is_some_and(|last| last.target_ms < sealed_oos[0].target_ms),
        "M0 chronological split boundaries overlap"
    );
    Ok(M0ChronologicalSplit {
        train,
        calibration,
        sealed_oos,
    })
}

pub fn train_m0_models(
    rows: &[M0TrainingRow],
    protocol_hash: &str,
    config: &M0TrainingConfig,
) -> anyhow::Result<M0TrainingResult> {
    train_m0_models_with_eligible_internal_features(
        rows,
        protocol_hash,
        config,
        &M0InternalFeature::ALL.into_iter().collect(),
    )
}

pub fn train_m0_models_with_eligible_internal_features(
    rows: &[M0TrainingRow],
    protocol_hash: &str,
    config: &M0TrainingConfig,
    eligible_internal_features: &BTreeSet<M0InternalFeature>,
) -> anyhow::Result<M0TrainingResult> {
    ensure!(
        !protocol_hash.trim().is_empty(),
        "M0 training protocol hash is empty"
    );
    ensure!(
        !eligible_internal_features.is_empty(),
        "M0 eligible Internal feature set is empty"
    );
    let split = chronological_m0_split(rows, config)?;
    let internal = select_channel(
        M0ModelKind::Internal,
        &split.train,
        &split.calibration,
        &split.sealed_oos,
        protocol_hash,
        config,
        eligible_internal_features,
    )?;

    let poly_train = poly_rows(&split.train);
    let poly_calibration = poly_rows(&split.calibration);
    let poly_sealed = poly_rows(&split.sealed_oos);
    let poly = if poly_train.len() >= config.min_training_events
        && poly_calibration.len() >= config.min_calibration_events
        && poly_sealed.len() >= config.min_sealed_oos_events
    {
        select_channel(
            M0ModelKind::PolyChallenger,
            &poly_train,
            &poly_calibration,
            &poly_sealed,
            protocol_hash,
            config,
            eligible_internal_features,
        )?
    } else {
        M0ChannelSelection {
            model: None,
            audits: Vec::new(),
            training_oof: Vec::new(),
            selection: Vec::new(),
            sealed_oos: Vec::new(),
        }
    };

    Ok(M0TrainingResult {
        internal_model: internal.model,
        poly_model: poly.model,
        internal_candidate_audits: internal.audits,
        poly_candidate_audits: poly.audits,
        internal_training_oof: internal.training_oof,
        poly_training_oof: poly.training_oof,
        internal_sealed_oos: internal.sealed_oos,
        poly_sealed_oos: poly.sealed_oos,
    })
}

fn select_channel(
    kind: M0ModelKind,
    train: &[M0TrainingRow],
    selection: &[M0TrainingRow],
    sealed_oos: &[M0TrainingRow],
    protocol_hash: &str,
    config: &M0TrainingConfig,
    eligible_internal_features: &BTreeSet<M0InternalFeature>,
) -> anyhow::Result<M0ChannelSelection> {
    let constant_probability =
        train.iter().map(|row| row.actual_up).sum::<f64>() / train.len().max(1) as f64;
    let mut audits = Vec::with_capacity(M0CandidateFamily::ALL.len());
    let mut survivors = Vec::new();

    for family in M0CandidateFamily::ALL {
        let specs = freeze_m0_candidate_feature_specs_with_eligible(
            kind,
            family,
            train,
            eligible_internal_features,
        );
        let encoded_width = 1 + specs
            .iter()
            .map(FrozenM0Feature::encoded_width)
            .sum::<usize>();
        let fitted = fit_channel(
            kind,
            family,
            train,
            selection,
            sealed_oos,
            protocol_hash,
            config,
            eligible_internal_features,
        );
        let (model, training_oof) = match fitted {
            Ok(fitted) => fitted,
            Err(error) => {
                audits.push(M0CandidateAudit {
                    family,
                    encoded_width,
                    oof_events: 0,
                    platt_slope: None,
                    model_version: None,
                    selection_metrics: M0CandidateMetrics::default(),
                    blockers: vec![format!("fit_failed:{error}")],
                });
                continue;
            }
        };
        let scored = score_rows(&model, kind, selection)?;
        let metrics = candidate_metrics(&scored, constant_probability);
        let blockers = candidate_selection_blockers(&metrics);
        let audit = M0CandidateAudit {
            family,
            encoded_width,
            oof_events: training_oof.len(),
            platt_slope: Some(model.platt_slope),
            model_version: Some(model.model_version.clone()),
            selection_metrics: metrics.clone(),
            blockers: blockers.clone(),
        };
        if blockers.is_empty() {
            survivors.push((
                metrics.brier.unwrap_or(f64::INFINITY),
                metrics.log_loss.unwrap_or(f64::INFINITY),
                family,
                model,
                training_oof,
            ));
        }
        audits.push(audit);
    }

    survivors.sort_by(|left, right| {
        left.0
            .total_cmp(&right.0)
            .then_with(|| left.1.total_cmp(&right.1))
            .then_with(|| left.2.cmp(&right.2))
    });
    let Some((_, _, _, model, training_oof)) = survivors.into_iter().next() else {
        return Ok(M0ChannelSelection {
            model: None,
            audits,
            training_oof: Vec::new(),
            selection: Vec::new(),
            sealed_oos: Vec::new(),
        });
    };
    let selection = score_rows(&model, kind, selection)?;
    let sealed_oos = score_rows(&model, kind, sealed_oos)?;
    Ok(M0ChannelSelection {
        model: Some(model),
        audits,
        training_oof,
        selection,
        sealed_oos,
    })
}

pub(super) fn train_m0_fixed_channel(
    kind: M0ModelKind,
    train: &[M0TrainingRow],
    selection: &[M0TrainingRow],
    historical_holdout: &[M0TrainingRow],
    protocol_hash: &str,
    config: &M0TrainingConfig,
    eligible_internal_features: &BTreeSet<M0InternalFeature>,
) -> anyhow::Result<M0FixedChannelTraining> {
    ensure!(
        kind == M0ModelKind::Lead5mChallenger,
        "fixed-channel training is reserved for Lead5m"
    );
    validate_training_config(config)?;
    ensure!(
        !protocol_hash.trim().is_empty(),
        "M0 training protocol hash is empty"
    );
    ensure!(
        train.len() >= config.min_training_events
            && selection.len() >= config.min_calibration_events
            && historical_holdout.len() >= config.min_sealed_oos_events,
        "Lead5m canonical cohorts are below configured minimums"
    );
    let ordered = train
        .iter()
        .chain(selection)
        .chain(historical_holdout)
        .collect::<Vec<_>>();
    ensure!(
        ordered
            .iter()
            .all(|row| valid_training_row(row) && row.lead5m.is_some()),
        "Lead5m training rows are invalid"
    );
    ensure!(
        ordered
            .windows(2)
            .all(|pair| pair[0].target_ms < pair[1].target_ms),
        "Lead5m fixed cohorts are not strictly chronological"
    );
    let selected = select_channel(
        kind,
        train,
        selection,
        historical_holdout,
        protocol_hash,
        config,
        eligible_internal_features,
    )?;
    Ok(M0FixedChannelTraining {
        model: selected.model,
        audits: selected.audits,
        training_oof: selected.training_oof,
        selection: selected.selection,
        historical_holdout: selected.sealed_oos,
    })
}

fn candidate_metrics(events: &[M0ScoredEvent], constant_probability: f64) -> M0CandidateMetrics {
    if events.is_empty() {
        return M0CandidateMetrics::default();
    }
    let constant_probability = constant_probability.clamp(1e-9, 1.0 - 1e-9);
    let mean = |values: Vec<f64>| values.iter().sum::<f64>() / values.len() as f64;
    let brier = mean(
        events
            .iter()
            .map(|event| (event.probability - event.actual_up).powi(2))
            .collect(),
    );
    let log_loss = mean(
        events
            .iter()
            .map(|event| binary_log_loss(event.probability, event.actual_up, 1e-9))
            .collect(),
    );
    let constant_brier = mean(
        events
            .iter()
            .map(|event| (constant_probability - event.actual_up).powi(2))
            .collect(),
    );
    let constant_log_loss = mean(
        events
            .iter()
            .map(|event| binary_log_loss(constant_probability, event.actual_up, 1e-9))
            .collect(),
    );
    let raw_structural_brier = mean(
        events
            .iter()
            .map(|event| (event.raw_structural_up_probability - event.actual_up).powi(2))
            .collect(),
    );
    let raw_structural_log_loss = mean(
        events
            .iter()
            .map(|event| {
                binary_log_loss(event.raw_structural_up_probability, event.actual_up, 1e-9)
            })
            .collect(),
    );
    M0CandidateMetrics {
        events: events.len(),
        brier: Some(brier),
        log_loss: Some(log_loss),
        constant_brier: Some(constant_brier),
        constant_log_loss: Some(constant_log_loss),
        raw_structural_brier: Some(raw_structural_brier),
        raw_structural_log_loss: Some(raw_structural_log_loss),
    }
}

fn candidate_selection_blockers(metrics: &M0CandidateMetrics) -> Vec<String> {
    let mut blockers = Vec::new();
    let Some(brier) = metrics.brier else {
        return vec!["selection_metrics_unavailable".to_string()];
    };
    let Some(log_loss) = metrics.log_loss else {
        return vec!["selection_metrics_unavailable".to_string()];
    };
    if brier >= 0.25 {
        blockers.push("brier_not_better_than_0.25".to_string());
    }
    if metrics
        .constant_brier
        .is_none_or(|benchmark| brier >= benchmark)
    {
        blockers.push("brier_not_better_than_constant".to_string());
    }
    if metrics
        .raw_structural_brier
        .is_none_or(|benchmark| brier >= benchmark)
    {
        blockers.push("brier_not_better_than_raw_structural".to_string());
    }
    if metrics
        .constant_log_loss
        .is_none_or(|benchmark| log_loss >= benchmark)
    {
        blockers.push("log_loss_not_better_than_constant".to_string());
    }
    if metrics
        .raw_structural_log_loss
        .is_none_or(|benchmark| log_loss >= benchmark)
    {
        blockers.push("log_loss_not_better_than_raw_structural".to_string());
    }
    blockers
}

fn validate_training_config(config: &M0TrainingConfig) -> anyhow::Result<()> {
    ensure!(
        config.train_fraction > 0.0
            && config.calibration_fraction > 0.0
            && config.train_fraction + config.calibration_fraction < 1.0
            && config.min_training_events > 0
            && config.min_calibration_events > 0
            && config.min_sealed_oos_events > 0,
        "invalid M0 chronological training configuration"
    );
    ensure!(
        config.optimizer.max_iterations > 0
            && config.optimizer.learning_rate > 0.0
            && config.optimizer.learning_rate <= 1.0
            && config.optimizer.l2_penalty >= 0.0
            && config.optimizer.convergence_tolerance > 0.0,
        "invalid M0 optimizer configuration"
    );
    Ok(())
}

fn valid_training_row(row: &M0TrainingRow) -> bool {
    row.sample_minute == 0
        && row.sample_time_ms == row.internal.generated_at_ms
        && row.target_ms > row.sample_time_ms
        && row.actual_up.is_finite()
        && (0.0..=1.0).contains(&row.actual_up)
        && row.raw_structural_up_probability.is_finite()
        && (0.0..=1.0).contains(&row.raw_structural_up_probability)
        && row
            .poly
            .as_ref()
            .is_none_or(|poly| poly.internal == row.internal)
        && row
            .lead5m
            .as_ref()
            .is_none_or(|lead5m| lead5m.internal == row.internal && lead5m.validate().is_ok())
}

fn poly_rows(rows: &[M0TrainingRow]) -> Vec<M0TrainingRow> {
    rows.iter()
        .filter(|row| row.poly.is_some())
        .cloned()
        .collect()
}

mod dataset;
mod feature_specs;
mod fitting;

pub use dataset::*;
pub use feature_specs::*;
use fitting::*;
