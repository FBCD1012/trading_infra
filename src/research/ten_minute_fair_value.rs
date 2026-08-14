use std::collections::{BTreeMap, BTreeSet};

use anyhow::{Context, ensure};
use serde::{Deserialize, Serialize};

use crate::{
    alpha::{
        FAIR_MODEL_SCHEMA_VERSION, FairModelTrainingSummary, FrozenGamFeature,
        FrozenTenMinuteFairModel, encode_model_input, predict_fair_probability, sigmoid,
        structural_up_probability_from_z,
    },
    event_contract::{EventContractPayoff, EventOutcome},
    features::ten_minute_model::{TenMinuteModelFeature, TenMinuteModelInput, TenMinuteModelValue},
    research::ten_minute_candidates::{
        drift::DriftStatus,
        features::{CandidateFeature, CandidateObservation, FeatureValue},
    },
};

#[derive(Debug, Clone, PartialEq)]
pub struct TenMinuteTrainingRow {
    pub event_cluster_id: String,
    pub sample_time_ms: i64,
    pub target_markout_ms: i64,
    pub input: TenMinuteModelInput,
    pub up_win: bool,
    pub flat: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct GamTrainingConfig {
    pub min_training_events: usize,
    pub oof_folds: usize,
    pub min_fold_training_events: usize,
    pub max_iterations: usize,
    pub learning_rate: f64,
    pub l2_penalty: f64,
    pub convergence_tolerance: f64,
}

impl Default for GamTrainingConfig {
    fn default() -> Self {
        Self {
            min_training_events: 300,
            oof_folds: 5,
            min_fold_training_events: 100,
            max_iterations: 200,
            learning_rate: 1.0,
            l2_penalty: 0.05,
            convergence_tolerance: 1e-7,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct EventFold {
    pub training_events: BTreeSet<String>,
    pub validation_events: BTreeSet<String>,
    pub training_through_ms: i64,
    pub validation_from_ms: i64,
}

#[derive(Debug, Clone)]
struct OofPrediction {
    event_cluster_id: String,
    raw_logit: f64,
    actual: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FairModelValidationSample {
    pub sample_id: String,
    pub event_cluster_id: String,
    pub sample_time_ms: i64,
    #[serde(default)]
    pub sample_minute: u32,
    pub fair_probability: f64,
    pub raw_probability: f64,
    pub actual_up: f64,
    #[serde(default)]
    pub flat: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct FairModelValidationState {
    pub samples: BTreeMap<String, FairModelValidationSample>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct FairModelPhaseValidationSummary {
    pub sample_minute: u32,
    pub actionable_samples: usize,
    pub actionable_independent_events: usize,
    pub independent_events: usize,
    pub fair_brier: f64,
    pub raw_brier: f64,
    pub fair_log_loss: f64,
    pub raw_log_loss: f64,
    pub ece: f64,
    pub directional_win_rate: Option<f64>,
    pub expectancy_r: Option<f64>,
    pub bootstrap_ev_ci_low: Option<f64>,
    pub bootstrap_ev_ci_high: Option<f64>,
    pub actionable: bool,
    pub blockers: Vec<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct FairModelValidationSummary {
    pub independent_events: usize,
    pub samples: usize,
    pub fair_brier: f64,
    pub raw_brier: f64,
    pub fair_log_loss: f64,
    pub raw_log_loss: f64,
    pub ece: f64,
    pub actionable_samples: usize,
    pub actionable_independent_events: usize,
    pub directional_win_rate: Option<f64>,
    pub expectancy_r: Option<f64>,
    pub bootstrap_ev_ci_low: Option<f64>,
    pub bootstrap_ev_ci_high: Option<f64>,
    pub phase_summaries: BTreeMap<u32, FairModelPhaseValidationSummary>,
    pub actionable_sample_minutes: Vec<u32>,
    pub shadow_actionable: bool,
    pub blockers: Vec<String>,
}

pub fn training_row_from_observation(observation: &CandidateObservation) -> TenMinuteTrainingRow {
    TenMinuteTrainingRow {
        event_cluster_id: observation.event_cluster_id.clone(),
        sample_time_ms: observation.sample_time_ms,
        target_markout_ms: observation.target_markout_ms,
        input: model_input_from_observation(observation),
        up_win: observation.up_win,
        flat: observation.flat,
    }
}

pub fn observe_future_model_validation(
    model: &FrozenTenMinuteFairModel,
    state: &mut FairModelValidationState,
    observations: &[CandidateObservation],
) -> anyhow::Result<usize> {
    let mut accepted = 0;
    for observation in observations {
        if observation.sample_time_ms <= model.trained_through_ms
            || state.samples.contains_key(&observation.sample_id)
        {
            continue;
        }
        let Some(FeatureValue::Numeric(z_to_strike)) =
            observation.values.get(&CandidateFeature::ZToStrike)
        else {
            continue;
        };
        let Some(sample_minute) = observation_sample_minute(observation) else {
            continue;
        };
        let input = model_input_from_observation(observation);
        let fair_probability = predict_fair_probability(model, &input)?.up_probability;
        let raw_probability = structural_up_probability_from_z(*z_to_strike);
        state.samples.insert(
            observation.sample_id.clone(),
            FairModelValidationSample {
                sample_id: observation.sample_id.clone(),
                event_cluster_id: observation.event_cluster_id.clone(),
                sample_time_ms: observation.sample_time_ms,
                sample_minute,
                fair_probability,
                raw_probability,
                actual_up: f64::from(!observation.flat && observation.up_win),
                flat: observation.flat,
            },
        );
        accepted += 1;
    }
    Ok(accepted)
}

pub fn evaluate_model_validation(
    state: &FairModelValidationState,
    min_events: usize,
    min_actionable_events: usize,
    max_ece: f64,
    drift_status: DriftStatus,
) -> FairModelValidationSummary {
    let event_counts =
        state
            .samples
            .values()
            .fold(BTreeMap::<&str, usize>::new(), |mut counts, sample| {
                *counts.entry(sample.event_cluster_id.as_str()).or_default() += 1;
                counts
            });
    let independent_events = event_counts.len();
    let total_weight = independent_events.max(1) as f64;
    let mut fair_brier = 0.0;
    let mut raw_brier = 0.0;
    let mut fair_log_loss = 0.0;
    let mut raw_log_loss = 0.0;
    let mut calibration_bins = [(0.0_f64, 0.0_f64, 0.0_f64); 10];
    for sample in state.samples.values() {
        let event_rows = event_counts[sample.event_cluster_id.as_str()] as f64;
        let weight = 1.0 / event_rows;
        fair_brier += weight * (sample.fair_probability - sample.actual_up).powi(2);
        raw_brier += weight * (sample.raw_probability - sample.actual_up).powi(2);
        fair_log_loss += weight * binary_log_loss(sample.fair_probability, sample.actual_up);
        raw_log_loss += weight * binary_log_loss(sample.raw_probability, sample.actual_up);
        let index = (sample.fair_probability * 10.0).floor().clamp(0.0, 9.0) as usize;
        calibration_bins[index].0 += weight;
        calibration_bins[index].1 += weight * sample.fair_probability;
        calibration_bins[index].2 += weight * sample.actual_up;
    }
    fair_brier /= total_weight;
    raw_brier /= total_weight;
    fair_log_loss /= total_weight;
    raw_log_loss /= total_weight;
    let ece = calibration_bins
        .iter()
        .filter(|(weight, _, _)| *weight > 0.0)
        .map(|(weight, probability, actual)| {
            weight / total_weight * (probability / weight - actual / weight).abs()
        })
        .sum::<f64>();

    let mut directional_by_event = BTreeMap::<&str, Vec<f64>>::new();
    let mut samples_by_phase = BTreeMap::<u32, Vec<&FairModelValidationSample>>::new();
    for sample in state.samples.values() {
        samples_by_phase
            .entry(sample.sample_minute)
            .or_default()
            .push(sample);
        if let Some(result) = validation_directional_result(sample) {
            directional_by_event
                .entry(sample.event_cluster_id.as_str())
                .or_default()
                .push(result);
        }
    }
    let actionable_samples = directional_by_event.values().map(Vec::len).sum::<usize>();
    let event_results = directional_by_event
        .values()
        .map(|results| mean_slice(results))
        .collect::<Vec<_>>();
    let actionable_independent_events = event_results.len();
    let directional_win_rate = (!event_results.is_empty()).then(|| {
        event_results.iter().filter(|result| **result > 0.0).count() as f64
            / event_results.len() as f64
    });
    let expectancy_r = (!event_results.is_empty()).then(|| mean_slice(&event_results));
    let (bootstrap_ev_ci_low, bootstrap_ev_ci_high) =
        bootstrap_event_mean_ci(&event_results, 1_000, 0x10_6d_5eed);

    let phase_summaries = samples_by_phase
        .into_iter()
        .map(|(sample_minute, samples)| {
            let event_counts =
                samples
                    .iter()
                    .fold(BTreeMap::<&str, usize>::new(), |mut counts, sample| {
                        *counts.entry(sample.event_cluster_id.as_str()).or_default() += 1;
                        counts
                    });
            let independent_events = event_counts.len();
            let total_weight = independent_events.max(1) as f64;
            let mut fair_brier = 0.0;
            let mut raw_brier = 0.0;
            let mut fair_log_loss = 0.0;
            let mut raw_log_loss = 0.0;
            let mut calibration_bins = [(0.0_f64, 0.0_f64, 0.0_f64); 10];
            let mut by_event = BTreeMap::<&str, Vec<f64>>::new();
            for sample in &samples {
                let weight = 1.0 / event_counts[sample.event_cluster_id.as_str()] as f64;
                fair_brier += weight * (sample.fair_probability - sample.actual_up).powi(2);
                raw_brier += weight * (sample.raw_probability - sample.actual_up).powi(2);
                fair_log_loss +=
                    weight * binary_log_loss(sample.fair_probability, sample.actual_up);
                raw_log_loss += weight * binary_log_loss(sample.raw_probability, sample.actual_up);
                let index = (sample.fair_probability * 10.0).floor().clamp(0.0, 9.0) as usize;
                calibration_bins[index].0 += weight;
                calibration_bins[index].1 += weight * sample.fair_probability;
                calibration_bins[index].2 += weight * sample.actual_up;
                if let Some(result) = validation_directional_result(sample) {
                    by_event
                        .entry(sample.event_cluster_id.as_str())
                        .or_default()
                        .push(result);
                }
            }
            fair_brier /= total_weight;
            raw_brier /= total_weight;
            fair_log_loss /= total_weight;
            raw_log_loss /= total_weight;
            let ece = calibration_bins
                .iter()
                .filter(|(weight, _, _)| *weight > 0.0)
                .map(|(weight, probability, actual)| {
                    weight / total_weight * (probability / weight - actual / weight).abs()
                })
                .sum::<f64>();
            let actionable_samples = by_event.values().map(Vec::len).sum::<usize>();
            let event_results = by_event
                .values()
                .map(|results| mean_slice(results))
                .collect::<Vec<_>>();
            let actionable_independent_events = event_results.len();
            let directional_win_rate = (!event_results.is_empty()).then(|| {
                event_results.iter().filter(|result| **result > 0.0).count() as f64
                    / event_results.len() as f64
            });
            let expectancy_r = (!event_results.is_empty()).then(|| mean_slice(&event_results));
            let (bootstrap_ev_ci_low, bootstrap_ev_ci_high) =
                bootstrap_event_mean_ci(&event_results, 1_000, 0x10_6d_5eed ^ sample_minute as u64);
            let mut blockers = Vec::new();
            if actionable_independent_events < min_actionable_events {
                blockers.push(format!("actionable_events<{min_actionable_events}"));
            }
            if fair_brier >= raw_brier {
                blockers.push("fair_brier>=raw_brier".to_string());
            }
            if fair_log_loss >= raw_log_loss {
                blockers.push("fair_log_loss>=raw_log_loss".to_string());
            }
            if ece > max_ece {
                blockers.push(format!("ece>{max_ece:.3}"));
            }
            if expectancy_r.is_none_or(|value| value <= 0.0) {
                blockers.push("directional_expectancy<=0".to_string());
            }
            if bootstrap_ev_ci_low.is_none_or(|value| value <= 0.0) {
                blockers.push("directional_ev_ci_crosses_zero".to_string());
            }
            let actionable = blockers.is_empty();
            (
                sample_minute,
                FairModelPhaseValidationSummary {
                    sample_minute,
                    actionable_samples,
                    actionable_independent_events,
                    independent_events,
                    fair_brier,
                    raw_brier,
                    fair_log_loss,
                    raw_log_loss,
                    ece,
                    directional_win_rate,
                    expectancy_r,
                    bootstrap_ev_ci_low,
                    bootstrap_ev_ci_high,
                    actionable,
                    blockers,
                },
            )
        })
        .collect::<BTreeMap<_, _>>();

    let mut blockers = Vec::new();
    if independent_events < min_events {
        blockers.push(format!("events<{min_events}"));
    }
    if fair_brier >= raw_brier {
        blockers.push("fair_brier>=raw_brier".to_string());
    }
    if fair_log_loss >= raw_log_loss {
        blockers.push("fair_log_loss>=raw_log_loss".to_string());
    }
    if ece > max_ece {
        blockers.push(format!("ece>{max_ece:.3}"));
    }
    if drift_status == DriftStatus::Drifted {
        blockers.push("drifted".to_string());
    }
    let actionable_sample_minutes = if blockers.is_empty() {
        phase_summaries
            .iter()
            .filter_map(|(minute, phase)| phase.actionable.then_some(*minute))
            .collect::<Vec<_>>()
    } else {
        Vec::new()
    };
    if actionable_sample_minutes.is_empty() {
        blockers.push("no_sample_phase_with_positive_expectancy_and_ci".to_string());
    }
    FairModelValidationSummary {
        independent_events,
        samples: state.samples.len(),
        fair_brier,
        raw_brier,
        fair_log_loss,
        raw_log_loss,
        ece,
        actionable_samples,
        actionable_independent_events,
        directional_win_rate,
        expectancy_r,
        bootstrap_ev_ci_low,
        bootstrap_ev_ci_high,
        phase_summaries,
        actionable_sample_minutes,
        shadow_actionable: blockers.is_empty(),
        blockers,
    }
}

fn validation_directional_result(sample: &FairModelValidationSample) -> Option<f64> {
    let payoff = EventContractPayoff::standard();
    let break_even = payoff.break_even_probability();
    if sample.fair_probability >= break_even {
        return Some(payoff.realized_r(if sample.actual_up > 0.5 {
            EventOutcome::Win
        } else if sample.flat {
            EventOutcome::Flat
        } else {
            EventOutcome::Loss
        }));
    }
    if 1.0 - sample.fair_probability >= break_even {
        return Some(payoff.realized_r(if sample.flat {
            EventOutcome::Flat
        } else if sample.actual_up > 0.5 {
            EventOutcome::Loss
        } else {
            EventOutcome::Win
        }));
    }
    None
}

fn mean_slice(values: &[f64]) -> f64 {
    values.iter().sum::<f64>() / values.len().max(1) as f64
}

fn bootstrap_event_mean_ci(
    values: &[f64],
    iterations: usize,
    mut state: u64,
) -> (Option<f64>, Option<f64>) {
    if values.is_empty() || iterations == 0 {
        return (None, None);
    }
    let mut means = Vec::with_capacity(iterations);
    for _ in 0..iterations {
        let mut total = 0.0;
        for _ in 0..values.len() {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            total += values[state as usize % values.len()];
        }
        means.push(total / values.len() as f64);
    }
    means.sort_by(f64::total_cmp);
    let low = means[((means.len() - 1) as f64 * 0.025).round() as usize];
    let high = means[((means.len() - 1) as f64 * 0.975).round() as usize];
    (Some(low), Some(high))
}

fn observation_sample_minute(observation: &CandidateObservation) -> Option<u32> {
    match observation.values.get(&CandidateFeature::SampleMinute) {
        Some(FeatureValue::Category(value)) => value.strip_prefix("M")?.parse().ok(),
        _ => None,
    }
}

fn model_input_from_observation(observation: &CandidateObservation) -> TenMinuteModelInput {
    let mut values = BTreeMap::new();
    for (candidate, value) in &observation.values {
        let Some(feature) = model_feature(*candidate) else {
            continue;
        };
        let value = match value {
            FeatureValue::Numeric(value) => TenMinuteModelValue::Numeric(*value),
            FeatureValue::Category(value) => TenMinuteModelValue::Category(value.clone()),
        };
        values.insert(feature, value);
    }
    TenMinuteModelInput {
        generated_at_ms: observation.sample_time_ms,
        values,
    }
}

fn model_feature(feature: CandidateFeature) -> Option<TenMinuteModelFeature> {
    Some(match feature {
        CandidateFeature::SampleMinute => TenMinuteModelFeature::SampleMinute,
        CandidateFeature::ZToStrike => TenMinuteModelFeature::ZToStrike,
        CandidateFeature::RemainingVolatilityBps => TenMinuteModelFeature::RemainingVolatilityBps,
        CandidateFeature::Return60sBps => TenMinuteModelFeature::Return60sBps,
        CandidateFeature::Return180sBps => TenMinuteModelFeature::Return180sBps,
        CandidateFeature::Return600sBps => TenMinuteModelFeature::Return600sBps,
        CandidateFeature::JumpScore => TenMinuteModelFeature::JumpScore,
        CandidateFeature::SpotPerpLeadBps => TenMinuteModelFeature::SpotPerpLeadBps,
        CandidateFeature::BasisChangeBps => TenMinuteModelFeature::BasisChangeBps,
        CandidateFeature::OiChangeBps => TenMinuteModelFeature::OiChangeBps,
        CandidateFeature::OiAccelerationBps => TenMinuteModelFeature::OiAccelerationBps,
        CandidateFeature::MicropriceOffsetBps => TenMinuteModelFeature::MicropriceOffsetBps,
        CandidateFeature::DepthImbalanceL5 => TenMinuteModelFeature::DepthImbalanceL5,
        CandidateFeature::MlofiL5 => TenMinuteModelFeature::MlofiL5,
        CandidateFeature::CancelExecuteImbalance => TenMinuteModelFeature::CancelExecuteImbalance,
        CandidateFeature::FlowImbalance60s => TenMinuteModelFeature::FlowImbalance60s,
        CandidateFeature::FlowImbalance600s => TenMinuteModelFeature::FlowImbalance600s,
        CandidateFeature::FlowDecayScore => TenMinuteModelFeature::FlowDecayScore,
        CandidateFeature::AbsorptionScore => TenMinuteModelFeature::AbsorptionScore,
        CandidateFeature::RefillScore => TenMinuteModelFeature::RefillScore,
        CandidateFeature::LiquidationImpulseUsdt => TenMinuteModelFeature::LiquidationImpulseUsdt,
        CandidateFeature::FlowState => TenMinuteModelFeature::FlowState,
        CandidateFeature::CvdTrend => TenMinuteModelFeature::CvdTrend,
        CandidateFeature::DepthPressure => TenMinuteModelFeature::DepthPressure,
        CandidateFeature::MarketCalibratedUpProbability
        | CandidateFeature::MarketProbabilityChange30s
        | CandidateFeature::MarketSpread
        | CandidateFeature::Return300sBps
        | CandidateFeature::DepthImbalanceL1
        | CandidateFeature::DepthImbalanceL10
        | CandidateFeature::VacuumScore
        | CandidateFeature::MarketRawUpProbability => return None,
    })
}

fn binary_log_loss(probability: f64, actual: f64) -> f64 {
    let probability = probability.clamp(1e-9, 1.0 - 1e-9);
    -(actual * probability.ln() + (1.0 - actual) * (1.0 - probability).ln())
}

pub fn event_group_weights(rows: &[TenMinuteTrainingRow]) -> Vec<f64> {
    let counts = rows
        .iter()
        .fold(BTreeMap::<&str, usize>::new(), |mut counts, row| {
            *counts.entry(row.event_cluster_id.as_str()).or_default() += 1;
            counts
        });
    rows.iter()
        .map(|row| 1.0 / counts[row.event_cluster_id.as_str()] as f64)
        .collect()
}

pub fn expanding_event_folds(
    rows: &[TenMinuteTrainingRow],
    fold_count: usize,
    min_training_events: usize,
) -> anyhow::Result<Vec<EventFold>> {
    ensure!(fold_count > 0, "OOF fold count must be positive");
    let events = sorted_events(rows);
    ensure!(
        events.len() > min_training_events,
        "not enough events for chronological OOF folds"
    );
    let remaining = events.len() - min_training_events;
    let chunk = remaining.div_ceil(fold_count).max(1);
    let mut folds = Vec::new();
    let mut validation_start = min_training_events;
    while validation_start < events.len() {
        let validation_end = (validation_start + chunk).min(events.len());
        let training_events = events[..validation_start]
            .iter()
            .map(|(id, _)| id.clone())
            .collect::<BTreeSet<_>>();
        let validation_events = events[validation_start..validation_end]
            .iter()
            .map(|(id, _)| id.clone())
            .collect::<BTreeSet<_>>();
        folds.push(EventFold {
            training_events,
            validation_events,
            training_through_ms: events[validation_start - 1].1,
            validation_from_ms: events[validation_start].1,
        });
        validation_start = validation_end;
    }
    Ok(folds)
}

pub fn train_fair_model(
    rows: &[TenMinuteTrainingRow],
    protocol_hash: &str,
    config: &GamTrainingConfig,
) -> anyhow::Result<FrozenTenMinuteFairModel> {
    ensure!(
        !protocol_hash.is_empty(),
        "fair-model protocol hash is empty"
    );
    ensure!(
        config.max_iterations > 0
            && config.learning_rate > 0.0
            && config.learning_rate <= 1.0
            && config.l2_penalty >= 0.0
            && config.convergence_tolerance > 0.0,
        "invalid GAM optimizer configuration"
    );
    let independent_events = rows
        .iter()
        .map(|row| row.event_cluster_id.as_str())
        .collect::<BTreeSet<_>>()
        .len();
    ensure!(
        independent_events >= config.min_training_events,
        "fair model requires at least {} independent events",
        config.min_training_events
    );

    let folds = expanding_event_folds(rows, config.oof_folds, config.min_fold_training_events)?;
    let mut oof = Vec::new();
    for fold in &folds {
        let training = rows
            .iter()
            .filter(|row| fold.training_events.contains(&row.event_cluster_id))
            .cloned()
            .collect::<Vec<_>>();
        let validation = rows
            .iter()
            .filter(|row| {
                fold.validation_events.contains(&row.event_cluster_id)
                    && row.sample_time_ms > fold.training_through_ms
            })
            .collect::<Vec<_>>();
        if validation.is_empty() {
            continue;
        }
        let specs = freeze_feature_specs(&training);
        let coefficients = fit_rows(&training, &specs, config)?;
        for row in validation {
            oof.push(OofPrediction {
                event_cluster_id: row.event_cluster_id.clone(),
                raw_logit: model_logit(&specs, &coefficients, &row.input)?,
                actual: f64::from(!row.flat && row.up_win),
            });
        }
    }
    ensure!(!oof.is_empty(), "chronological OOF predictions are empty");
    let oof_weights = oof_group_weights(&oof);
    let (platt_intercept, platt_slope) = fit_platt(&oof, &oof_weights, config)?;

    let feature_specs = freeze_feature_specs(rows);
    let coefficients = fit_rows(rows, &feature_specs, config)?;
    let trained_through_ms = rows
        .iter()
        .map(|row| row.target_markout_ms)
        .max()
        .context("training rows are empty")?;
    let raw_oof_brier = weighted_brier(
        oof.iter()
            .map(|item| (sigmoid(item.raw_logit), item.actual)),
        &oof_weights,
    );
    let calibrated_oof_brier = weighted_brier(
        oof.iter().map(|item| {
            (
                sigmoid(platt_intercept + platt_slope * item.raw_logit),
                item.actual,
            )
        }),
        &oof_weights,
    );
    let model_version = stable_hash(&format!(
        "{protocol_hash}|{trained_through_ms}|{}|{:.12}|{:.12}",
        independent_events, platt_intercept, platt_slope
    ));
    Ok(FrozenTenMinuteFairModel {
        schema_version: FAIR_MODEL_SCHEMA_VERSION.to_string(),
        model_version: format!("ten-minute-gam-platt-v2-{model_version}"),
        protocol_hash: protocol_hash.to_string(),
        trained_through_ms,
        feature_specs,
        coefficients,
        platt_intercept,
        platt_slope,
        training_summary: FairModelTrainingSummary {
            independent_events,
            rows: rows.len(),
            out_of_fold_rows: oof.len(),
            raw_oof_brier: Some(raw_oof_brier),
            calibrated_oof_brier: Some(calibrated_oof_brier),
        },
        actionable_sample_minutes: Vec::new(),
        shadow_actionable: false,
    })
}

fn sorted_events(rows: &[TenMinuteTrainingRow]) -> Vec<(String, i64)> {
    let mut events = BTreeMap::<String, i64>::new();
    for row in rows {
        events
            .entry(row.event_cluster_id.clone())
            .and_modify(|timestamp| *timestamp = (*timestamp).max(row.target_markout_ms))
            .or_insert(row.target_markout_ms);
    }
    let mut events = events.into_iter().collect::<Vec<_>>();
    events.sort_by(|left, right| left.1.cmp(&right.1).then_with(|| left.0.cmp(&right.0)));
    events
}

fn freeze_feature_specs(rows: &[TenMinuteTrainingRow]) -> Vec<FrozenGamFeature> {
    let mut specs = Vec::new();
    for feature in TenMinuteModelFeature::ALL {
        if feature.is_categorical() {
            let levels = rows
                .iter()
                .filter_map(|row| match row.input.values.get(&feature) {
                    Some(TenMinuteModelValue::Category(value)) => Some(value.clone()),
                    _ => None,
                })
                .collect::<BTreeSet<_>>()
                .into_iter()
                .collect::<Vec<_>>();
            if !levels.is_empty() {
                specs.push(FrozenGamFeature::Categorical { feature, levels });
            }
            continue;
        }
        let mut values = rows
            .iter()
            .filter_map(|row| match row.input.values.get(&feature) {
                Some(TenMinuteModelValue::Numeric(value)) if value.is_finite() => Some(*value),
                _ => None,
            })
            .collect::<Vec<_>>();
        if values.len() < 3 {
            continue;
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
        let mut knots = [0.25, 0.5, 0.75]
            .into_iter()
            .map(|q| (quantile(&values, q) - median) / scale)
            .collect::<Vec<_>>();
        knots.sort_by(f64::total_cmp);
        knots.dedup_by(|left, right| (*left - *right).abs() < 1e-12);
        specs.push(FrozenGamFeature::Numeric {
            feature,
            median,
            scale,
            knots,
        });
    }
    specs
}

fn fit_rows(
    rows: &[TenMinuteTrainingRow],
    specs: &[FrozenGamFeature],
    config: &GamTrainingConfig,
) -> anyhow::Result<Vec<f64>> {
    let design = rows
        .iter()
        .map(|row| encode_model_input(specs, &row.input))
        .collect::<anyhow::Result<Vec<_>>>()?;
    let outcomes = rows
        .iter()
        .map(|row| f64::from(!row.flat && row.up_win))
        .collect::<Vec<_>>();
    fit_weighted_logistic(
        &design,
        &outcomes,
        &event_group_weights(rows),
        config.l2_penalty,
        config,
    )
}

fn fit_platt(
    predictions: &[OofPrediction],
    weights: &[f64],
    config: &GamTrainingConfig,
) -> anyhow::Result<(f64, f64)> {
    let design = predictions
        .iter()
        .map(|prediction| vec![1.0, prediction.raw_logit])
        .collect::<Vec<_>>();
    let outcomes = predictions
        .iter()
        .map(|prediction| prediction.actual)
        .collect::<Vec<_>>();
    let coefficients = fit_weighted_logistic(&design, &outcomes, weights, 1e-4, config)?;
    ensure!(
        coefficients[1] > 0.0,
        "Platt calibration slope must be positive; the OOF model ranking is inverted"
    );
    Ok((coefficients[0], coefficients[1]))
}

pub(crate) fn fit_weighted_logistic(
    design: &[Vec<f64>],
    outcomes: &[f64],
    weights: &[f64],
    l2_penalty: f64,
    config: &GamTrainingConfig,
) -> anyhow::Result<Vec<f64>> {
    ensure!(
        !design.is_empty() && design.len() == outcomes.len() && design.len() == weights.len(),
        "invalid logistic training matrix"
    );
    let width = design[0].len();
    ensure!(width > 0, "logistic training matrix has no columns");
    ensure!(
        design.iter().all(|row| row.len() == width),
        "ragged design matrix"
    );
    let mut coefficients = vec![0.0; width];
    let total_weight = weights.iter().sum::<f64>().max(f64::EPSILON);
    let positive = outcomes
        .iter()
        .zip(weights)
        .map(|(outcome, weight)| outcome * weight)
        .sum::<f64>();
    let initial_probability = ((positive + 0.5) / (total_weight + 1.0)).clamp(1e-6, 1.0 - 1e-6);
    coefficients[0] = (initial_probability / (1.0 - initial_probability)).ln();

    let mut converged = false;
    for _ in 0..config.max_iterations {
        let mut gradient = vec![0.0; width];
        let mut hessian = vec![vec![0.0; width]; width];
        for ((row, outcome), weight) in design.iter().zip(outcomes).zip(weights) {
            let probability = sigmoid(dot(row, &coefficients));
            let residual = (probability - outcome) * weight / total_weight;
            let curvature = probability * (1.0 - probability) * weight / total_weight;
            for column in 0..width {
                gradient[column] += residual * row[column];
                for other in 0..width {
                    hessian[column][other] += curvature * row[column] * row[other];
                }
            }
        }
        for column in 1..width {
            gradient[column] += l2_penalty * coefficients[column];
            hessian[column][column] += l2_penalty;
        }
        for (column, row) in hessian.iter_mut().enumerate() {
            row[column] += 1e-8;
        }
        let delta = solve_linear_system(hessian, gradient)?;
        let max_delta = delta.iter().map(|value| value.abs()).fold(0.0, f64::max);
        for (coefficient, delta) in coefficients.iter_mut().zip(delta) {
            *coefficient -= config.learning_rate * delta.clamp(-5.0, 5.0);
        }
        ensure!(
            coefficients.iter().all(|value| value.is_finite()),
            "logistic coefficients became non-finite"
        );
        if max_delta * config.learning_rate <= config.convergence_tolerance.sqrt() {
            converged = true;
            break;
        }
    }
    ensure!(converged, "logistic optimizer did not converge");
    Ok(coefficients)
}

fn solve_linear_system(mut matrix: Vec<Vec<f64>>, mut rhs: Vec<f64>) -> anyhow::Result<Vec<f64>> {
    let size = rhs.len();
    for pivot in 0..size {
        let best = (pivot..size)
            .max_by(|left, right| {
                matrix[*left][pivot]
                    .abs()
                    .total_cmp(&matrix[*right][pivot].abs())
            })
            .context("empty linear system")?;
        ensure!(
            matrix[best][pivot].abs() > 1e-12,
            "singular logistic Hessian"
        );
        matrix.swap(pivot, best);
        rhs.swap(pivot, best);
        let divisor = matrix[pivot][pivot];
        for column in pivot..size {
            matrix[pivot][column] /= divisor;
        }
        rhs[pivot] /= divisor;
        for row in 0..size {
            if row == pivot {
                continue;
            }
            let factor = matrix[row][pivot];
            if factor == 0.0 {
                continue;
            }
            for column in pivot..size {
                matrix[row][column] -= factor * matrix[pivot][column];
            }
            rhs[row] -= factor * rhs[pivot];
        }
    }
    ensure!(
        rhs.iter().all(|value| value.is_finite()),
        "linear solve is non-finite"
    );
    Ok(rhs)
}

fn model_logit(
    specs: &[FrozenGamFeature],
    coefficients: &[f64],
    input: &TenMinuteModelInput,
) -> anyhow::Result<f64> {
    let encoded = encode_model_input(specs, input)?;
    ensure!(
        encoded.len() == coefficients.len(),
        "model coefficient mismatch"
    );
    Ok(dot(&encoded, coefficients))
}

fn oof_group_weights(predictions: &[OofPrediction]) -> Vec<f64> {
    let counts = predictions
        .iter()
        .fold(BTreeMap::<&str, usize>::new(), |mut counts, item| {
            *counts.entry(item.event_cluster_id.as_str()).or_default() += 1;
            counts
        });
    predictions
        .iter()
        .map(|item| 1.0 / counts[item.event_cluster_id.as_str()] as f64)
        .collect()
}

fn weighted_brier(predictions: impl Iterator<Item = (f64, f64)>, weights: &[f64]) -> f64 {
    let values = predictions.collect::<Vec<_>>();
    let total_weight = weights.iter().sum::<f64>().max(f64::EPSILON);
    values
        .iter()
        .zip(weights)
        .map(|((prediction, actual), weight)| weight * (prediction - actual).powi(2))
        .sum::<f64>()
        / total_weight
}

fn quantile(values: &[f64], quantile: f64) -> f64 {
    values[((values.len() - 1) as f64 * quantile).round() as usize]
}

fn dot(left: &[f64], right: &[f64]) -> f64 {
    left.iter()
        .zip(right)
        .map(|(left, right)| left * right)
        .sum()
}

fn stable_hash(value: &str) -> String {
    let mut hash = 0xcbf2_9ce4_8422_2325_u64;
    for byte in value.as_bytes() {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    format!("{hash:016x}")
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use super::{OofPrediction, fit_platt};

    use crate::{
        alpha::{FairModelTrainingSummary, FrozenTenMinuteFairModel, predict_fair_probability},
        features::ten_minute_model::{
            TenMinuteModelFeature, TenMinuteModelInput, TenMinuteModelValue,
        },
        research::ten_minute_candidates::{
            drift::DriftStatus,
            features::{CandidateFeature, CandidateObservation, FeatureValue},
        },
        research::ten_minute_fair_value::{
            FairModelValidationSample, FairModelValidationState, GamTrainingConfig,
            TenMinuteTrainingRow, evaluate_model_validation, event_group_weights,
            expanding_event_folds, observe_future_model_validation, train_fair_model,
        },
    };

    fn row(event: usize, snapshot: usize, z: f64, up_win: bool) -> TenMinuteTrainingRow {
        let target_markout_ms = (event as i64 + 1) * 600_000;
        TenMinuteTrainingRow {
            event_cluster_id: format!("event-{event:04}"),
            sample_time_ms: event as i64 * 600_000 + snapshot as i64 * 60_000,
            target_markout_ms,
            input: TenMinuteModelInput {
                generated_at_ms: event as i64 * 600_000 + snapshot as i64 * 60_000,
                values: BTreeMap::from([
                    (
                        TenMinuteModelFeature::SampleMinute,
                        TenMinuteModelValue::Category(format!("M{snapshot}")),
                    ),
                    (
                        TenMinuteModelFeature::ZToStrike,
                        TenMinuteModelValue::Numeric(z),
                    ),
                ]),
            },
            up_win,
            flat: false,
        }
    }

    #[test]
    fn platt_calibration_rejects_an_inverted_oof_ranking() {
        let predictions = vec![
            OofPrediction {
                event_cluster_id: "event-1".to_string(),
                raw_logit: -2.0,
                actual: 1.0,
            },
            OofPrediction {
                event_cluster_id: "event-2".to_string(),
                raw_logit: -1.0,
                actual: 1.0,
            },
            OofPrediction {
                event_cluster_id: "event-3".to_string(),
                raw_logit: 1.0,
                actual: 0.0,
            },
            OofPrediction {
                event_cluster_id: "event-4".to_string(),
                raw_logit: 2.0,
                actual: 0.0,
            },
        ];
        let error = fit_platt(
            &predictions,
            &[1.0, 1.0, 1.0, 1.0],
            &GamTrainingConfig::default(),
        )
        .expect_err("inverted OOF ranking must be rejected");

        assert!(error.to_string().contains("slope must be positive"));
    }

    #[test]
    fn event_group_weights_sum_to_one_per_event() {
        let rows = vec![
            row(1, 0, -1.0, true),
            row(1, 3, -0.5, true),
            row(1, 5, 0.0, true),
            row(1, 8, 0.5, true),
            row(2, 0, 1.0, false),
        ];

        let weights = event_group_weights(&rows);

        assert_eq!(weights, vec![0.25, 0.25, 0.25, 0.25, 1.0]);
    }

    #[test]
    fn expanding_folds_are_event_grouped_and_strictly_chronological() {
        let rows = (0..30)
            .flat_map(|event| {
                [
                    row(event, 0, event as f64, event % 2 == 0),
                    row(event, 3, event as f64, event % 2 == 0),
                ]
            })
            .collect::<Vec<_>>();

        let folds = expanding_event_folds(&rows, 4, 10).expect("folds");

        assert!(!folds.is_empty());
        for fold in folds {
            assert!(fold.training_events.is_disjoint(&fold.validation_events));
            assert!(fold.training_through_ms < fold.validation_from_ms);
        }
    }

    #[test]
    fn regularized_gam_learns_nonlinear_u_shape_deterministically() {
        let rows = (0..180)
            .map(|event| {
                let rank = (event * 37) % 180;
                let z = -3.0 + 6.0 * rank as f64 / 179.0;
                row(event, 0, z, z.abs() >= 1.35)
            })
            .collect::<Vec<_>>();
        let config = GamTrainingConfig {
            min_training_events: 60,
            oof_folds: 4,
            min_fold_training_events: 60,
            max_iterations: 1_500,
            learning_rate: 0.15,
            l2_penalty: 0.02,
            convergence_tolerance: 1e-7,
        };

        let first = train_fair_model(&rows, "protocol", &config).expect("train");
        let second = train_fair_model(&rows, "protocol", &config).expect("train again");
        assert_eq!(first, second);
        assert!(first.training_summary.out_of_fold_rows > 0);

        let input = |z: f64| TenMinuteModelInput {
            generated_at_ms: first.trained_through_ms + 1,
            values: BTreeMap::from([
                (
                    TenMinuteModelFeature::SampleMinute,
                    TenMinuteModelValue::Category("M0".to_string()),
                ),
                (
                    TenMinuteModelFeature::ZToStrike,
                    TenMinuteModelValue::Numeric(z),
                ),
            ]),
        };
        let low = predict_fair_probability(&first, &input(-2.5))
            .expect("low")
            .up_probability;
        let middle = predict_fair_probability(&first, &input(0.0))
            .expect("middle")
            .up_probability;
        let high = predict_fair_probability(&first, &input(2.5))
            .expect("high")
            .up_probability;

        assert!(low > middle + 0.15, "low={low} middle={middle}");
        assert!(high > middle + 0.15, "high={high} middle={middle}");
    }

    #[test]
    fn probability_quality_alone_cannot_make_a_negative_ev_model_actionable() {
        let mut validation = FairModelValidationState::default();
        for event in 0..100 {
            validation.samples.insert(
                format!("sample-{event}"),
                FairModelValidationSample {
                    sample_id: format!("sample-{event}"),
                    event_cluster_id: format!("event-{event}"),
                    sample_time_ms: event as i64 * 600_000,
                    sample_minute: 0,
                    fair_probability: 0.56,
                    raw_probability: 0.50,
                    actual_up: f64::from(event < 54),
                    flat: false,
                },
            );
        }

        let summary = evaluate_model_validation(&validation, 100, 50, 0.04, DriftStatus::Stable);

        assert!(summary.fair_brier < summary.raw_brier);
        assert!(summary.fair_log_loss < summary.raw_log_loss);
        assert!(!summary.shadow_actionable);
        assert!(
            summary
                .blockers
                .iter()
                .any(|blocker| blocker.contains("expectancy"))
        );
    }

    #[test]
    fn validation_only_approves_profitable_sample_phases() {
        let mut validation = FairModelValidationState::default();
        for event in 0..100 {
            for (sample_minute, fair_probability, actual_up) in
                [(0, 0.80, event < 80), (3, 0.40, event < 60)]
            {
                let sample_id = format!("sample-{event}-M{sample_minute}");
                validation.samples.insert(
                    sample_id.clone(),
                    FairModelValidationSample {
                        sample_id,
                        event_cluster_id: format!("event-{event}"),
                        sample_time_ms: event as i64 * 600_000 + sample_minute as i64 * 60_000,
                        sample_minute,
                        fair_probability,
                        raw_probability: 0.50,
                        actual_up: f64::from(actual_up),
                        flat: false,
                    },
                );
            }
        }

        let summary = evaluate_model_validation(&validation, 100, 50, 0.25, DriftStatus::Stable);

        assert!(summary.shadow_actionable);
        assert_eq!(summary.actionable_sample_minutes, vec![0]);
        assert!(summary.phase_summaries[&0].actionable);
        assert!(!summary.phase_summaries[&3].actionable);
        assert!(summary.phase_summaries[&0].bootstrap_ev_ci_low.unwrap() > 0.0);
        assert!(summary.phase_summaries[&3].expectancy_r.unwrap() < 0.0);
    }

    #[test]
    fn future_only_model_validation_uses_independent_post_training_events() {
        let model = FrozenTenMinuteFairModel {
            schema_version: "ten-minute-fair-model.v2".to_string(),
            model_version: "constant-80pct".to_string(),
            protocol_hash: "protocol".to_string(),
            trained_through_ms: 600_000,
            feature_specs: Vec::new(),
            coefficients: vec![0.0],
            platt_intercept: (0.8_f64 / 0.2).ln(),
            platt_slope: 1e-9,
            training_summary: FairModelTrainingSummary::default(),
            actionable_sample_minutes: vec![0],
            shadow_actionable: false,
        };
        let observation = |event: usize, sample_time_ms: i64| CandidateObservation {
            sample_id: format!("sample-{event}-{sample_time_ms}"),
            event_cluster_id: format!("event-{event}"),
            sample_time_ms,
            target_markout_ms: sample_time_ms + 600_000,
            up_win: true,
            flat: false,
            values: BTreeMap::from([
                (
                    CandidateFeature::SampleMinute,
                    FeatureValue::Category("M0".to_string()),
                ),
                (CandidateFeature::ZToStrike, FeatureValue::Numeric(0.0)),
            ]),
        };
        let rows = vec![
            observation(0, 600_000),
            observation(1, 1_200_000),
            observation(1, 1_260_000),
            observation(2, 1_800_000),
            observation(3, 2_400_000),
        ];
        let mut validation = FairModelValidationState::default();

        let accepted = observe_future_model_validation(&model, &mut validation, &rows)
            .expect("future validation");
        let summary = evaluate_model_validation(&validation, 3, 3, 0.25, DriftStatus::Stable);

        assert_eq!(accepted, 4);
        assert_eq!(summary.independent_events, 3);
        assert!(summary.fair_brier < summary.raw_brier);
        assert!(summary.fair_log_loss < summary.raw_log_loss);
        assert!(summary.shadow_actionable);
    }
}
