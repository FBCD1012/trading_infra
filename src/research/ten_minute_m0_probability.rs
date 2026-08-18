use std::{collections::BTreeSet, fs, path::Path};

use anyhow::{Context, ensure};
use serde::{Deserialize, Serialize};

use crate::{
    alpha::{
        FrozenM0Feature, FrozenM0ProbabilityModelV1, M0CandidateFamily, M0ModelFeature,
        M0ModelKind, M0ProbabilityInput, M0TrainingSummary, TenMinutePricingContextV1,
        encode_m0_feature_specs, predict_m0_probability, validate_m0_model,
    },
    features::ten_minute_m0_probability::{
        M0FeatureValue, M0InternalFeature, M0InternalInput, M0Lead5mFeature, M0Lead5mInput,
        M0PolyFeature, M0PolyInput, PolyEligibility, build_m0_internal_input, build_m0_poly_input,
    },
    research::{
        oos_kernel::sha256_hex,
        ten_minute_fair_value::{GamTrainingConfig, fit_weighted_logistic},
        ten_minute_m0_dataset::M0CoreRowV1,
        ten_minute_pricing::LoadedTenMinutePricingMarkouts,
    },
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

pub fn persist_m0_model_atomic(
    path: &Path,
    model: &FrozenM0ProbabilityModelV1,
    expected_kind: M0ModelKind,
    expected_protocol_hash: &str,
) -> anyhow::Result<()> {
    validate_m0_model_identity(model, expected_kind, expected_protocol_hash)?;
    trading_infra::storage::atomic_json::write_pretty_durable(path, model)
        .with_context(|| format!("failed to persist M0 model {}", path.display()))
}

pub fn load_m0_model(
    path: &Path,
    expected_kind: M0ModelKind,
    expected_protocol_hash: &str,
) -> anyhow::Result<FrozenM0ProbabilityModelV1> {
    let bytes =
        fs::read(path).with_context(|| format!("failed to read M0 model {}", path.display()))?;
    let model: FrozenM0ProbabilityModelV1 = serde_json::from_slice(&bytes)
        .with_context(|| format!("failed to decode M0 model {}", path.display()))?;
    validate_m0_model_identity(&model, expected_kind, expected_protocol_hash)?;
    Ok(model)
}

fn validate_m0_model_identity(
    model: &FrozenM0ProbabilityModelV1,
    expected_kind: M0ModelKind,
    expected_protocol_hash: &str,
) -> anyhow::Result<()> {
    ensure!(
        !expected_protocol_hash.trim().is_empty(),
        "expected M0 protocol hash must be non-empty"
    );
    validate_m0_model(model)?;
    ensure!(
        model.model_kind == expected_kind,
        "M0 model kind does not match artifact channel"
    );
    ensure!(
        model.protocol_hash == expected_protocol_hash,
        "M0 model protocol mismatch"
    );
    Ok(())
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct M0DatasetSummary {
    pub input_rows: usize,
    pub accepted_events: usize,
    pub rejected_legacy_schema: usize,
    pub rejected_late: usize,
    pub rejected_incomplete: usize,
    pub rejected_inconsistent_contract: usize,
    pub rejected_protocol_mismatch: usize,
    pub rejected_settlement_source: usize,
    pub rejected_non_m0: usize,
    pub rejected_capture_delay: usize,
    pub rejected_duplicate_event: usize,
    pub rejected_missing_context: usize,
    pub rejected_inconsistent_context: usize,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct M0SettledEvent {
    pub sample_id: String,
    pub event_cluster_id: String,
    pub sample_time_ms: i64,
    pub target_markout_ms: i64,
    pub sample_minute: u32,
    pub raw_structural_up_probability: Option<f64>,
    pub up_win: bool,
    pub flat: bool,
    pub up_result_r: f64,
    pub feature_context: TenMinutePricingContextV1,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct M0Dataset {
    pub events: Vec<M0SettledEvent>,
    pub summary: M0DatasetSummary,
}

pub fn build_m0_dataset(
    loaded: &LoadedTenMinutePricingMarkouts,
    expected_protocol_hash: &str,
    sample_capture_max_delay_ms: i64,
) -> anyhow::Result<M0Dataset> {
    ensure!(
        !expected_protocol_hash.trim().is_empty(),
        "expected M0 source protocol hash must be non-empty"
    );
    ensure!(
        sample_capture_max_delay_ms >= 0 && sample_capture_max_delay_ms < MINUTE_MS,
        "M0 sample capture delay must be within one minute"
    );

    let mut summary = M0DatasetSummary {
        input_rows: loaded.input_rows,
        rejected_legacy_schema: loaded.rejected_legacy_schema,
        rejected_late: loaded.rejected_late,
        rejected_incomplete: loaded.rejected_incomplete,
        rejected_inconsistent_contract: loaded.rejected_inconsistent_contract,
        rejected_protocol_mismatch: loaded.rejected_protocol_mismatch,
        rejected_settlement_source: loaded.rejected_settlement_source,
        ..Default::default()
    };
    let mut records = loaded.accepted.iter().collect::<Vec<_>>();
    records.sort_by(|left, right| {
        left.target_markout_ms
            .cmp(&right.target_markout_ms)
            .then_with(|| left.event_cluster_id.cmp(&right.event_cluster_id))
            .then_with(|| left.sample_time_ms.cmp(&right.sample_time_ms))
            .then_with(|| left.sample_id.cmp(&right.sample_id))
    });
    let mut admitted_events = BTreeSet::new();
    let mut events = Vec::new();

    for record in records {
        if record.protocol_hash.as_deref() != Some(expected_protocol_hash) {
            summary.rejected_protocol_mismatch += 1;
            continue;
        }
        let Some(context) = record.context.as_ref() else {
            summary.rejected_missing_context += 1;
            continue;
        };
        let base = &context.base;
        let elapsed_ms = record.sample_time_ms.saturating_sub(base.window_start_ms);
        if elapsed_ms < 0 {
            summary.rejected_inconsistent_context += 1;
            continue;
        }
        let sample_minute = elapsed_ms.div_euclid(MINUTE_MS) as u32;
        if sample_minute != 0 {
            summary.rejected_non_m0 += 1;
            continue;
        }
        if elapsed_ms.rem_euclid(MINUTE_MS) > sample_capture_max_delay_ms {
            summary.rejected_capture_delay += 1;
            continue;
        }
        let context_consistent = context.schema_version == "ten_minute_pricing_context.v1"
            && context.generated_at_ms == record.sample_time_ms
            && base.generated_at_ms == record.sample_time_ms
            && base.target_settlement_ms == record.target_markout_ms
            && record
                .target_markout_ms
                .saturating_sub(base.window_start_ms)
                == TEN_MINUTE_MS;
        if !context_consistent {
            summary.rejected_inconsistent_context += 1;
            continue;
        }
        if !admitted_events.insert(record.event_cluster_id.clone()) {
            summary.rejected_duplicate_event += 1;
            continue;
        }

        let mut feature_context = context.clone();
        feature_context.base.mfe_bps = None;
        feature_context.base.mae_bps = None;
        feature_context.base.strike_cross_count = 0;
        events.push(M0SettledEvent {
            sample_id: record.sample_id.clone(),
            event_cluster_id: record.event_cluster_id.clone(),
            sample_time_ms: record.sample_time_ms,
            target_markout_ms: record.target_markout_ms,
            sample_minute,
            raw_structural_up_probability: record.raw_structural_up_probability,
            up_win: record.up_win,
            flat: record.flat,
            up_result_r: record.up_result_r,
            feature_context,
        });
    }

    summary.accepted_events = events.len();
    Ok(M0Dataset { events, summary })
}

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
pub struct M0ScoredEvent {
    pub event_cluster_id: String,
    pub sample_time_ms: i64,
    pub target_ms: i64,
    pub probability: f64,
    pub raw_structural_up_probability: f64,
    pub actual_up: f64,
    pub flat: bool,
    pub remaining_volatility_bps: Option<f64>,
    pub internal_missing_count: usize,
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
            .map(|event| binary_log_loss(event.probability, event.actual_up))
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
            .map(|event| binary_log_loss(constant_probability, event.actual_up))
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
            .map(|event| binary_log_loss(event.raw_structural_up_probability, event.actual_up))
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

fn binary_log_loss(probability: f64, actual: f64) -> f64 {
    let probability = probability.clamp(1e-9, 1.0 - 1e-9);
    -(actual * probability.ln() + (1.0 - actual) * (1.0 - probability).ln())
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

fn fit_channel(
    kind: M0ModelKind,
    family: M0CandidateFamily,
    train: &[M0TrainingRow],
    calibration: &[M0TrainingRow],
    sealed_oos: &[M0TrainingRow],
    protocol_hash: &str,
    config: &M0TrainingConfig,
    eligible_internal_features: &BTreeSet<M0InternalFeature>,
) -> anyhow::Result<(FrozenM0ProbabilityModelV1, Vec<M0ScoredEvent>)> {
    let raw_training_oof =
        expanding_training_oof(kind, family, train, config, eligible_internal_features)?;
    ensure!(
        !raw_training_oof.is_empty(),
        "M0 expanding OOF calibration cohort is empty"
    );
    let specs = freeze_m0_candidate_feature_specs_with_eligible(
        kind,
        family,
        train,
        eligible_internal_features,
    );
    ensure!(!specs.is_empty(), "M0 feature specifications are empty");
    let coefficients = fit_channel_coefficients(kind, train, &specs, config)?;
    let platt_design = raw_training_oof
        .iter()
        .map(|observation| vec![1.0, observation.raw_logit])
        .collect::<Vec<_>>();
    let outcomes = raw_training_oof
        .iter()
        .map(|observation| observation.event.actual_up)
        .collect::<Vec<_>>();
    let weights = vec![1.0; raw_training_oof.len()];
    let platt = fit_weighted_logistic(&platt_design, &outcomes, &weights, 1e-4, &config.optimizer)?;
    ensure!(
        platt.len() == 2 && platt[1] > 0.0,
        "M0 Platt slope must be positive"
    );
    let training_oof = raw_training_oof
        .into_iter()
        .map(|mut observation| {
            observation.event.probability =
                sigmoid_local(platt[0] + platt[1] * observation.raw_logit);
            observation.event
        })
        .collect::<Vec<_>>();
    let training_through_ms = train
        .iter()
        .map(|row| row.target_ms)
        .max()
        .context("M0 training cohort is empty")?;
    let calibration_through_ms = calibration
        .iter()
        .map(|row| row.target_ms)
        .max()
        .context("M0 calibration cohort is empty")?;
    let sealed_oos_through_ms = sealed_oos
        .iter()
        .map(|row| row.target_ms)
        .max()
        .context("M0 sealed OOS cohort is empty")?;
    let (volatility_low_upper, volatility_mid_upper) = volatility_tertiles(train);
    let identity = serde_json::to_vec(&(
        kind,
        family,
        protocol_hash,
        training_through_ms,
        &specs,
        &coefficients,
        &platt,
    ))?;
    let model_version = format!("m0-gam-platt-v1-{}", sha256_hex(&identity));
    Ok((
        FrozenM0ProbabilityModelV1 {
            schema_version: "ten-minute-m0-probability-model.v1".to_string(),
            model_version,
            model_kind: kind,
            protocol_hash: protocol_hash.to_string(),
            trained_through_ms: training_through_ms,
            feature_specs: specs,
            coefficients,
            platt_intercept: platt[0],
            platt_slope: platt[1],
            training_summary: M0TrainingSummary {
                selected_candidate: family,
                independent_events: train.len() + calibration.len(),
                training_rows: train.len(),
                training_oof_rows: training_oof.len(),
                calibration_rows: calibration.len(),
                sealed_oos_rows: sealed_oos.len(),
                training_through_ms,
                calibration_through_ms,
                sealed_oos_through_ms,
                volatility_low_upper,
                volatility_mid_upper,
            },
        },
        training_oof,
    ))
}

#[derive(Debug, Clone)]
struct M0RawOofEvent {
    event: M0ScoredEvent,
    raw_logit: f64,
}

fn expanding_training_oof(
    kind: M0ModelKind,
    family: M0CandidateFamily,
    train: &[M0TrainingRow],
    config: &M0TrainingConfig,
    eligible_internal_features: &BTreeSet<M0InternalFeature>,
) -> anyhow::Result<Vec<M0RawOofEvent>> {
    let start = config
        .optimizer
        .min_fold_training_events
        .max(3)
        .min(train.len());
    if start >= train.len() || config.optimizer.oof_folds == 0 {
        return Ok(Vec::new());
    }
    let chunk = (train.len() - start)
        .div_ceil(config.optimizer.oof_folds)
        .max(1);
    let mut scored = Vec::new();
    let mut validation_start = start;
    while validation_start < train.len() {
        let validation_end = (validation_start + chunk).min(train.len());
        let prior = &train[..validation_start];
        let specs = freeze_m0_candidate_feature_specs_with_eligible(
            kind,
            family,
            prior,
            eligible_internal_features,
        );
        if specs.is_empty() {
            validation_start = validation_end;
            continue;
        }
        let coefficients = fit_channel_coefficients(kind, prior, &specs, config)?;
        for row in &train[validation_start..validation_end] {
            let input = row_input(row, kind).context("M0 OOF channel input unavailable")?;
            let encoded = encode_m0_feature_specs(&specs, input)?;
            let raw_logit = dot(&encoded, &coefficients)?;
            scored.push(M0RawOofEvent {
                event: scored_event(row, sigmoid_local(raw_logit)),
                raw_logit,
            });
        }
        validation_start = validation_end;
    }
    Ok(scored)
}

fn fit_channel_coefficients(
    kind: M0ModelKind,
    rows: &[M0TrainingRow],
    specs: &[FrozenM0Feature],
    config: &M0TrainingConfig,
) -> anyhow::Result<Vec<f64>> {
    let design = rows
        .iter()
        .map(|row| {
            let input = row_input(row, kind).context("M0 channel input is unavailable")?;
            encode_m0_feature_specs(specs, input)
        })
        .collect::<anyhow::Result<Vec<_>>>()?;
    let outcomes = rows.iter().map(|row| row.actual_up).collect::<Vec<_>>();
    let weights = vec![1.0; rows.len()];
    fit_weighted_logistic(
        &design,
        &outcomes,
        &weights,
        config.optimizer.l2_penalty,
        &config.optimizer,
    )
}

fn score_rows(
    model: &FrozenM0ProbabilityModelV1,
    kind: M0ModelKind,
    rows: &[M0TrainingRow],
) -> anyhow::Result<Vec<M0ScoredEvent>> {
    rows.iter()
        .filter(|row| row.sample_time_ms > model.trained_through_ms)
        .map(|row| {
            let input = row_input(row, kind).context("M0 scoring channel input unavailable")?;
            let prediction = predict_m0_probability(model, input, row.sample_time_ms)?;
            Ok(scored_event(row, prediction.up_probability))
        })
        .collect()
}

fn scored_event(row: &M0TrainingRow, probability: f64) -> M0ScoredEvent {
    M0ScoredEvent {
        event_cluster_id: row.event_cluster_id.clone(),
        sample_time_ms: row.sample_time_ms,
        target_ms: row.target_ms,
        probability,
        raw_structural_up_probability: row.raw_structural_up_probability,
        actual_up: row.actual_up,
        flat: row.flat,
        remaining_volatility_bps: row
            .internal
            .numeric(M0InternalFeature::RemainingVolatilityBps),
        internal_missing_count: M0InternalFeature::ALL
            .iter()
            .filter(|feature| !row.internal.values.contains_key(feature))
            .count(),
    }
}

fn row_input(row: &M0TrainingRow, kind: M0ModelKind) -> Option<M0ProbabilityInput<'_>> {
    match kind {
        M0ModelKind::Internal => Some(M0ProbabilityInput::Internal(&row.internal)),
        M0ModelKind::PolyChallenger => row.poly.as_ref().map(M0ProbabilityInput::Poly),
        M0ModelKind::Lead5mChallenger => row.lead5m.as_ref().map(M0ProbabilityInput::Lead5m),
    }
}

pub fn freeze_m0_candidate_feature_specs(
    kind: M0ModelKind,
    family: M0CandidateFamily,
    rows: &[M0TrainingRow],
) -> Vec<FrozenM0Feature> {
    freeze_m0_candidate_feature_specs_with_eligible(
        kind,
        family,
        rows,
        &M0InternalFeature::ALL.into_iter().collect(),
    )
}

pub fn freeze_m0_candidate_feature_specs_with_eligible(
    kind: M0ModelKind,
    family: M0CandidateFamily,
    rows: &[M0TrainingRow],
    eligible_internal_features: &BTreeSet<M0InternalFeature>,
) -> Vec<FrozenM0Feature> {
    let mut specs = Vec::new();
    let internal_features = match family {
        M0CandidateFamily::CoreLinear => CORE_INTERNAL_FEATURES.as_slice(),
        M0CandidateFamily::AllLinear | M0CandidateFamily::FullGam => {
            M0InternalFeature::ALL.as_slice()
        }
    };
    for &feature in internal_features {
        if !eligible_internal_features.contains(&feature) {
            continue;
        }
        let model_feature = M0ModelFeature::Internal(feature);
        if feature.is_categorical() {
            let levels = rows
                .iter()
                .filter_map(|row| match row.internal.values.get(&feature) {
                    Some(M0FeatureValue::Category(value)) => Some(value.clone()),
                    _ => None,
                })
                .collect::<BTreeSet<_>>()
                .into_iter()
                .collect::<Vec<_>>();
            if !levels.is_empty() {
                specs.push(FrozenM0Feature::Categorical {
                    feature: model_feature,
                    levels,
                });
            }
        } else {
            push_numeric_spec(
                &mut specs,
                model_feature,
                rows.iter().filter_map(|row| row.internal.numeric(feature)),
                family == M0CandidateFamily::FullGam,
            );
        }
    }
    if kind == M0ModelKind::PolyChallenger {
        for feature in M0PolyFeature::ALL {
            push_numeric_spec(
                &mut specs,
                M0ModelFeature::Poly(feature),
                rows.iter()
                    .filter_map(|row| row.poly.as_ref()?.numeric(feature)),
                family == M0CandidateFamily::FullGam,
            );
        }
    }
    if kind == M0ModelKind::Lead5mChallenger {
        for feature in M0Lead5mFeature::ALL {
            push_numeric_spec(
                &mut specs,
                M0ModelFeature::Lead5m(feature),
                rows.iter()
                    .filter_map(|row| row.lead5m.as_ref()?.numeric(feature)),
                family == M0CandidateFamily::FullGam,
            );
        }
    }
    specs
}

fn push_numeric_spec(
    specs: &mut Vec<FrozenM0Feature>,
    feature: M0ModelFeature,
    values: impl Iterator<Item = f64>,
    with_knots: bool,
) {
    let mut values = values.filter(|value| value.is_finite()).collect::<Vec<_>>();
    if values.len() < 3 {
        return;
    }
    values.sort_by(f64::total_cmp);
    let median = quantile(&values, 0.5);
    let mean = values.iter().sum::<f64>() / values.len() as f64;
    let variance = values
        .iter()
        .map(|value| (value - mean).powi(2))
        .sum::<f64>()
        / values.len() as f64;
    let scale = variance.sqrt().max(1e-9);
    let mut knots = if with_knots {
        [0.25, 0.5, 0.75]
            .into_iter()
            .map(|q| (quantile(&values, q) - median) / scale)
            .collect::<Vec<_>>()
    } else {
        Vec::new()
    };
    knots.sort_by(f64::total_cmp);
    knots.dedup_by(|left, right| (*left - *right).abs() < 1e-12);
    specs.push(FrozenM0Feature::Numeric {
        feature,
        median,
        scale,
        knots,
    });
}

fn volatility_tertiles(rows: &[M0TrainingRow]) -> (Option<f64>, Option<f64>) {
    let mut values = rows
        .iter()
        .filter_map(|row| {
            row.internal
                .numeric(M0InternalFeature::RemainingVolatilityBps)
        })
        .filter(|value| value.is_finite())
        .collect::<Vec<_>>();
    if values.len() < 3 {
        return (None, None);
    }
    values.sort_by(f64::total_cmp);
    (
        Some(quantile(&values, 1.0 / 3.0)),
        Some(quantile(&values, 2.0 / 3.0)),
    )
}

fn quantile(values: &[f64], q: f64) -> f64 {
    values[((values.len() - 1) as f64 * q).round() as usize]
}

fn dot(left: &[f64], right: &[f64]) -> anyhow::Result<f64> {
    ensure!(left.len() == right.len(), "M0 model coefficient mismatch");
    let value = left.iter().zip(right).map(|(a, b)| a * b).sum::<f64>();
    ensure!(value.is_finite(), "M0 model logit is not finite");
    Ok(value)
}

fn sigmoid_local(value: f64) -> f64 {
    let value = value.clamp(-35.0, 35.0);
    1.0 / (1.0 + (-value).exp())
}
