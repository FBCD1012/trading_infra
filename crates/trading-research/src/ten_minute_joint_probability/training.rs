use std::collections::BTreeMap;

use anyhow::{ensure, Context};
use serde::{Deserialize, Serialize};
use trading_core::{
    logistic_training::{fit_weighted_logistic, LogisticTrainingConfig},
    probability_math::sigmoid_clamped_35 as sigmoid,
};

use crate::{
    ten_minute_m2::{freeze_m2_model, predict_m2_probability, M2Candidate, M2DatasetRow, M2Phase},
    ten_minute_path_risk_v2::{
        predict_path_risk_v2_row, train_v2_volatility_head, PathRiskV2Dataset, PathRiskV2Phase,
        PathRiskV2Row, V2VolatilityTrainingConfig, VolatilityRegimeV1,
    },
};

use super::{
    JointProbabilityArtifactV1, JointProbabilityRowV1, JointProbabilitySourceTierV1,
    JOINT_PROBABILITY_SCHEMA_V1,
};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct JointProbabilityTrainingConfig {
    pub seed_fraction: f64,
    pub meta_training_fraction: f64,
    pub selection_fraction: f64,
    pub embargo_windows: usize,
    pub base_l2_penalty: f64,
    pub joint_l2_grid: Vec<f64>,
    pub path_config: V2VolatilityTrainingConfig,
}

impl Default for JointProbabilityTrainingConfig {
    fn default() -> Self {
        Self {
            seed_fraction: 0.45,
            meta_training_fraction: 0.15,
            selection_fraction: 0.20,
            embargo_windows: 6,
            base_l2_penalty: 0.05,
            joint_l2_grid: vec![0.001, 0.003, 0.01, 0.03, 0.1],
            // This is repeated for three outer folds; retain the same algorithms but use a
            // bounded research budget so the historical joint run is practical on a laptop.
            path_config: V2VolatilityTrainingConfig {
                scale_iterations: 120,
                quantile_iterations: 12,
                coverage_bootstrap_iterations: 40,
                ..V2VolatilityTrainingConfig::default()
            },
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct JointProbabilityMetrics {
    pub events: usize,
    pub brier: f64,
    pub log_loss: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct JointProbabilityTrainingReport {
    pub schema_version: String,
    pub meta_training_events: usize,
    pub selection_events: usize,
    pub holdout_events: usize,
    pub embargo_windows: usize,
    pub selected_l2_penalty: f64,
    pub selection_metrics: JointProbabilityMetrics,
    pub holdout_metrics: JointProbabilityMetrics,
    pub blockers: Vec<String>,
    pub actionable: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct JointProbabilityTrainingOutput {
    pub artifact: JointProbabilityArtifactV1,
    pub report: JointProbabilityTrainingReport,
    pub historical_rows: Vec<JointProbabilityRowV1>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JointProbabilityTrainingProgress {
    pub completed_steps: usize,
    pub total_steps: usize,
    pub stage: String,
}

impl JointProbabilityTrainingProgress {
    pub fn new(completed_steps: usize, total_steps: usize, stage: impl Into<String>) -> Self {
        Self {
            completed_steps,
            total_steps,
            stage: stage.into(),
        }
    }

    pub fn fraction(&self) -> f64 {
        self.completed_steps as f64 / self.total_steps.max(1) as f64
    }

    pub fn render(&self) -> String {
        format!(
            "{}/{} · {}",
            self.completed_steps, self.total_steps, self.stage
        )
    }
}

pub fn format_joint_training_progress(
    progress: &JointProbabilityTrainingProgress,
    elapsed_secs: u64,
) -> String {
    let filled = (progress.fraction() * 24.0).round() as usize;
    let bar = format!("{}{}", "#".repeat(filled), "-".repeat(24 - filled));
    format!(
        "[训练] [{bar}] {:>3.0}% · {} · 已耗时={elapsed_secs}s",
        progress.fraction() * 100.0,
        progress.render(),
    )
}

/// Returns nine pre-settlement inputs. The realized direction is intentionally absent.
pub fn joint_probability_features(row: &JointProbabilityRowV1) -> anyhow::Result<Vec<f64>> {
    row.validate()?;
    let logit = |p: f64| {
        let p = p.clamp(1e-6, 1.0 - 1e-6);
        (p / (1.0 - p)).ln()
    };
    let asymmetry = |upper: f64, lower: f64| {
        let total = upper + lower;
        if total > 0.0 {
            (upper - lower) / total
        } else {
            0.0
        }
    };
    let values = vec![
        logit(row.m2_up_probability),
        logit(row.m3_up_probability),
        asymmetry(row.m2_upper_p80_bps, row.m2_lower_p80_bps),
        asymmetry(row.m3_upper_p80_bps, row.m3_lower_p80_bps),
        row.m2_predicted_scale_bps.ln(),
        row.m3_predicted_scale_bps.ln(),
        f64::from(row.volatility_regime == "medium"),
        f64::from(row.volatility_regime == "high"),
        logit(row.m3_up_probability) - logit(row.m2_up_probability),
    ];
    ensure!(
        values.iter().all(|v| v.is_finite()),
        "joint features are non-finite"
    );
    Ok(values)
}

pub fn predict_joint_probability(
    artifact: &JointProbabilityArtifactV1,
    row: &JointProbabilityRowV1,
) -> anyhow::Result<f64> {
    artifact.validate()?;
    let x = joint_probability_features(row)?;
    let z = artifact.coefficients[0]
        + x.iter()
            .zip(&artifact.feature_means)
            .zip(&artifact.feature_scales)
            .zip(artifact.coefficients.iter().skip(1))
            .map(|(((value, mean), scale), coefficient)| coefficient * (value - mean) / scale)
            .sum::<f64>();
    let probability = sigmoid(z);
    ensure!(
        probability.is_finite() && (0.0..=1.0).contains(&probability),
        "invalid joint probability prediction"
    );
    Ok(probability)
}

/// Trains only on rows earlier than each fold. Base M2/M3 and Path Risk models are refit
/// before producing their fold's inputs, so no final-window labels can leak into the joint fit.
pub fn train_joint_probability_walk_forward(
    dataset: &PathRiskV2Dataset,
    config: &JointProbabilityTrainingConfig,
) -> anyhow::Result<JointProbabilityTrainingOutput> {
    train_joint_probability_walk_forward_with_progress(dataset, config, |_| {})
}

pub fn train_joint_probability_walk_forward_with_progress<F>(
    dataset: &PathRiskV2Dataset,
    config: &JointProbabilityTrainingConfig,
    mut progress: F,
) -> anyhow::Result<JointProbabilityTrainingOutput>
where
    F: FnMut(JointProbabilityTrainingProgress),
{
    ensure!(
        !dataset.actionable,
        "joint historical dataset must be research-only"
    );
    ensure!(
        config.seed_fraction + config.meta_training_fraction + config.selection_fraction < 1.0,
        "invalid joint fractions"
    );
    let events = paired_events(dataset)?;
    let n = events.len();
    let seed = (n as f64 * config.seed_fraction).floor() as usize;
    let meta_end = seed + (n as f64 * config.meta_training_fraction).floor() as usize;
    let selection_end = meta_end + (n as f64 * config.selection_fraction).floor() as usize;
    ensure!(
        seed >= 200 && selection_end + config.embargo_windows < n,
        "insufficient historical windows for nested joint split"
    );

    progress(JointProbabilityTrainingProgress::new(
        1,
        6,
        "第1折：M2/M3 与路径模型",
    ));
    let meta = fold_rows(
        dataset,
        &events[..seed],
        &events[seed + config.embargo_windows..meta_end],
        config,
        1,
        "第1折",
        &mut progress,
    )?;
    progress(JointProbabilityTrainingProgress::new(
        2,
        6,
        "第2折：M2/M3 与路径模型",
    ));
    let selection = fold_rows(
        dataset,
        &events[..meta_end],
        &events[meta_end + config.embargo_windows..selection_end],
        config,
        2,
        "第2折",
        &mut progress,
    )?;
    progress(JointProbabilityTrainingProgress::new(
        3,
        6,
        "第3折：M2/M3 与路径模型",
    ));
    let holdout = fold_rows(
        dataset,
        &events[..selection_end],
        &events[selection_end + config.embargo_windows..],
        config,
        3,
        "第3折",
        &mut progress,
    )?;
    ensure!(
        !meta.is_empty() && !selection.is_empty() && !holdout.is_empty(),
        "empty nested joint fold"
    );

    progress(JointProbabilityTrainingProgress::new(
        4,
        6,
        "选择联合正则化参数",
    ));
    let (l2, selection_metrics) = config
        .joint_l2_grid
        .iter()
        .copied()
        .map(|l2| {
            let artifact = fit_joint(&meta, l2)?;
            Ok::<_, anyhow::Error>((l2, metrics(&artifact, &selection)?))
        })
        .collect::<anyhow::Result<Vec<_>>>()?
        .into_iter()
        .min_by(|a, b| a.1.log_loss.total_cmp(&b.1.log_loss))
        .context("empty joint L2 grid")?;
    progress(JointProbabilityTrainingProgress::new(
        5,
        6,
        "拟合最终联合概率",
    ));
    let mut fitted_rows = meta.clone();
    fitted_rows.extend(selection.iter().cloned());
    let mut artifact = fit_joint(&fitted_rows, l2)?;
    artifact.trained_through_ms = fitted_rows
        .iter()
        .map(|r| r.target_settlement_ms)
        .max()
        .context("empty joint fit")?;
    artifact.protocol_hash = format!("nested-walk-forward:{}", dataset.source_sha256);
    artifact.model_version = format!("joint-probability-v1-{}", artifact.trained_through_ms);
    progress(JointProbabilityTrainingProgress::new(
        6,
        6,
        "评估历史留出段",
    ));
    let holdout_metrics = metrics(&artifact, &holdout)?;
    let mut blockers = vec!["historical_reconstructed_not_future_oos".to_string()];
    let m2_base = holdout
        .iter()
        .map(|r| r.m2_up_probability)
        .collect::<Vec<_>>();
    let m3_base = holdout
        .iter()
        .map(|r| r.m3_up_probability)
        .collect::<Vec<_>>();
    let (best_brier, best_log_loss) = best_baseline_metrics([
        probability_metrics(&holdout, &m2_base),
        probability_metrics(&holdout, &m3_base),
    ]);
    if holdout_metrics.brier >= best_brier {
        blockers.push("joint_holdout_brier_not_better_than_best_base".into());
    }
    if holdout_metrics.log_loss >= best_log_loss {
        blockers.push("joint_holdout_log_loss_not_better_than_best_base".into());
    }
    artifact.blockers = blockers.clone();
    artifact.validate()?;
    let meta_training_events = meta.len();
    let selection_events = selection.len();
    let holdout_events = holdout.len();
    let mut historical_rows = meta;
    historical_rows.extend(selection);
    historical_rows.extend(holdout);
    Ok(JointProbabilityTrainingOutput {
        artifact,
        report: JointProbabilityTrainingReport {
            schema_version: JOINT_PROBABILITY_SCHEMA_V1.to_string(),
            meta_training_events,
            selection_events,
            holdout_events,
            embargo_windows: config.embargo_windows,
            selected_l2_penalty: l2,
            selection_metrics,
            holdout_metrics,
            blockers,
            actionable: false,
        },
        historical_rows,
    })
}

#[derive(Clone)]
struct Event<'a> {
    m2: &'a PathRiskV2Row,
    m3: &'a PathRiskV2Row,
}

fn paired_events(dataset: &PathRiskV2Dataset) -> anyhow::Result<Vec<Event<'_>>> {
    let mut map = BTreeMap::new();
    for row in &dataset.rows {
        let entry = map.entry(row.window_start_ms).or_insert((None, None));
        match row.phase {
            PathRiskV2Phase::M2 => entry.0 = Some(row),
            PathRiskV2Phase::M3 => entry.1 = Some(row),
        }
    }
    map.into_values()
        .map(|(m2, m3)| {
            let (m2, m3) = (
                m2.context("missing M2 path row")?,
                m3.context("missing M3 path row")?,
            );
            ensure!(
                m2.actual_up == m3.actual_up && m2.target_settlement_ms == m3.target_settlement_ms,
                "phase label mismatch"
            );
            Ok(Event { m2, m3 })
        })
        .collect()
}

fn fold_rows<F>(
    dataset: &PathRiskV2Dataset,
    prior: &[Event<'_>],
    predict: &[Event<'_>],
    config: &JointProbabilityTrainingConfig,
    completed_step: usize,
    fold_name: &str,
    progress: &mut F,
) -> anyhow::Result<Vec<JointProbabilityRowV1>>
where
    F: FnMut(JointProbabilityTrainingProgress),
{
    let cutoff = prior
        .last()
        .context("empty prior fold")?
        .m2
        .target_settlement_ms;
    progress(JointProbabilityTrainingProgress::new(
        completed_step,
        6,
        format!("{fold_name}：拟合 M2 概率"),
    ));
    let m2 = fit_base(
        prior.iter().map(|e| e.m2),
        M2Candidate::M2ZOnly,
        cutoff,
        config,
    )?;
    progress(JointProbabilityTrainingProgress::new(
        completed_step,
        6,
        format!("{fold_name}：拟合 M3 概率"),
    ));
    let m3 = fit_base(
        prior.iter().map(|e| e.m3),
        M2Candidate::M3DistanceShadow,
        cutoff,
        config,
    )?;
    let rows = dataset
        .rows
        .iter()
        .filter(|row| row.target_settlement_ms <= cutoff)
        .cloned()
        .collect::<Vec<_>>();
    let path_data = PathRiskV2Dataset {
        schema_version: dataset.schema_version.clone(),
        source_sha256: format!("{}:{cutoff}", dataset.source_sha256),
        independent_windows: prior.len(),
        rows,
        actionable: false,
    };
    progress(JointProbabilityTrainingProgress::new(
        completed_step,
        6,
        format!("{fold_name}：训练 PathRisk 原始 P80"),
    ));
    let path = train_v2_volatility_head(&path_data, None, &config.path_config)?;
    progress(JointProbabilityTrainingProgress::new(
        completed_step,
        6,
        format!("{fold_name}：生成联合特征"),
    ));
    predict
        .iter()
        .map(|event| {
            let p2 = predict_m2_probability(&m2, &m2_row(event.m2)?)?.up_probability;
            let p3 = predict_m2_probability(&m3, &m2_row(event.m3)?)?.up_probability;
            let r2 = predict_path_risk_v2_row(&path, event.m2)?;
            let r3 = predict_path_risk_v2_row(&path, event.m3)?;
            let regime = match r3.regime {
                VolatilityRegimeV1::Low => "low",
                VolatilityRegimeV1::Medium => "medium",
                VolatilityRegimeV1::High => "high",
            };
            let row = JointProbabilityRowV1 {
                schema_version: JOINT_PROBABILITY_SCHEMA_V1.into(),
                event_id: event.m2.event_cluster_id.clone(),
                window_start_ms: event.m2.window_start_ms,
                target_settlement_ms: event.m2.target_settlement_ms,
                m2_observation_ms: event.m2.observation_time_ms,
                m3_observation_ms: event.m3.observation_time_ms,
                m2_up_probability: p2,
                m3_up_probability: p3,
                m2_upper_p80_bps: r2.raw_upper_bps[1],
                m2_lower_p80_bps: r2.raw_lower_bps[1],
                m2_predicted_scale_bps: r2.predicted_scale_bps,
                m3_upper_p80_bps: r3.raw_upper_bps[1],
                m3_lower_p80_bps: r3.raw_lower_bps[1],
                m3_predicted_scale_bps: r3.predicted_scale_bps,
                volatility_regime: regime.into(),
                actual_up: event.m2.actual_up,
                source_tier: JointProbabilitySourceTierV1::HistoricalReconstructed,
                actionable: false,
            };
            row.validate()?;
            Ok(row)
        })
        .collect()
}

fn fit_base<'a>(
    rows: impl Iterator<Item = &'a PathRiskV2Row>,
    candidate: M2Candidate,
    cutoff: i64,
    config: &JointProbabilityTrainingConfig,
) -> anyhow::Result<crate::ten_minute_m2::FrozenM2ProbabilityModel> {
    let rows = rows.map(m2_row).collect::<anyhow::Result<Vec<_>>>()?;
    let provisional = freeze_m2_model(
        candidate,
        "joint-fold",
        cutoff,
        &rows,
        vec![0.0; 2],
        config.base_l2_penalty,
    )?;
    let design = rows
        .iter()
        .map(|r| {
            let value = if candidate == M2Candidate::M2ZOnly {
                r.z_remaining
            } else {
                r.distance_to_strike_bps
            };
            vec![
                1.0,
                (value - provisional.feature_means[0]) / provisional.feature_scales[0],
            ]
        })
        .collect::<Vec<_>>();
    let labels = rows
        .iter()
        .map(|r| f64::from(r.actual_up))
        .collect::<Vec<_>>();
    let coefficients = fit_weighted_logistic(
        &design,
        &labels,
        &vec![1.0; rows.len()],
        config.base_l2_penalty,
        &LogisticTrainingConfig::default(),
    )?;
    freeze_m2_model(
        candidate,
        "joint-fold",
        cutoff,
        &rows,
        coefficients,
        config.base_l2_penalty,
    )
}

fn m2_row(row: &PathRiskV2Row) -> anyhow::Result<M2DatasetRow> {
    let phase = if row.phase == PathRiskV2Phase::M2 {
        M2Phase::M2
    } else {
        M2Phase::M3
    };
    let distance = 10_000.0 * (row.current_price - row.strike_price) / row.strike_price;
    let denominator = row.remaining_volatility_bps * (phase.remaining_secs() as f64 / 600.0).sqrt();
    ensure!(
        denominator.is_finite() && denominator > 0.0,
        "invalid M2 fold volatility"
    );
    Ok(M2DatasetRow {
        event_cluster_id: row.event_cluster_id.clone(),
        phase,
        window_start_ms: row.window_start_ms,
        observation_time_ms: row.observation_time_ms,
        observation_id: format!("{}:{:?}", row.event_cluster_id, row.phase),
        target_settlement_ms: row.target_settlement_ms,
        strike_price: row.strike_price,
        current_price: row.current_price,
        distance_to_strike_bps: distance,
        m0_remaining_volatility_bps: row.remaining_volatility_bps,
        remaining_secs: phase.remaining_secs(),
        z_remaining: distance / denominator,
        price_change_60s_bps: row.price_change_bps.get(&60).copied(),
        actual_up: row.actual_up,
    })
}

fn fit_joint(
    rows: &[JointProbabilityRowV1],
    l2: f64,
) -> anyhow::Result<JointProbabilityArtifactV1> {
    let x = rows
        .iter()
        .map(joint_probability_features)
        .collect::<anyhow::Result<Vec<_>>>()?;
    let means = (0..x[0].len())
        .map(|i| x.iter().map(|r| r[i]).sum::<f64>() / x.len() as f64)
        .collect::<Vec<_>>();
    let scales = (0..means.len())
        .map(|i| {
            (x.iter().map(|r| (r[i] - means[i]).powi(2)).sum::<f64>() / x.len() as f64)
                .sqrt()
                .max(1e-9)
        })
        .collect::<Vec<_>>();
    let design = x
        .iter()
        .map(|r| {
            let mut z = vec![1.0];
            z.extend(
                r.iter()
                    .zip(&means)
                    .zip(&scales)
                    .map(|((v, m), s)| (v - m) / s),
            );
            z
        })
        .collect::<Vec<_>>();
    let labels = rows
        .iter()
        .map(|r| f64::from(r.actual_up))
        .collect::<Vec<_>>();
    let coefficients = fit_weighted_logistic(
        &design,
        &labels,
        &vec![1.0; rows.len()],
        l2,
        &LogisticTrainingConfig::default(),
    )?;
    Ok(JointProbabilityArtifactV1 {
        schema_version: JOINT_PROBABILITY_SCHEMA_V1.into(),
        model_version: "pending".into(),
        protocol_hash: "pending".into(),
        trained_through_ms: 1,
        feature_names: JointProbabilityArtifactV1::FEATURE_NAMES
            .iter()
            .map(|v| (*v).into())
            .collect(),
        feature_means: means,
        feature_scales: scales,
        coefficients,
        source_tier: JointProbabilitySourceTierV1::HistoricalReconstructed,
        blockers: vec!["historical_reconstructed_not_future_oos".into()],
        actionable: false,
    })
}

fn metrics(
    artifact: &JointProbabilityArtifactV1,
    rows: &[JointProbabilityRowV1],
) -> anyhow::Result<JointProbabilityMetrics> {
    let values = rows
        .iter()
        .map(|r| Ok::<_, anyhow::Error>((r.actual_up, predict_joint_probability(artifact, r)?)))
        .collect::<anyhow::Result<Vec<_>>>()?;
    Ok(probability_metrics_labels(
        &rows.iter().map(|r| r.actual_up).collect::<Vec<_>>(),
        &values.iter().map(|(_, p)| *p).collect::<Vec<_>>(),
    ))
}

fn probability_metrics(
    rows: &[JointProbabilityRowV1],
    probabilities: &[f64],
) -> JointProbabilityMetrics {
    probability_metrics_labels(
        &rows.iter().map(|r| r.actual_up).collect::<Vec<_>>(),
        probabilities,
    )
}
fn best_baseline_metrics(bases: [JointProbabilityMetrics; 2]) -> (f64, f64) {
    (
        bases[0].brier.min(bases[1].brier),
        bases[0].log_loss.min(bases[1].log_loss),
    )
}

#[cfg(test)]
mod baseline_tests {
    use super::*;

    #[test]
    fn baseline_metrics_use_independent_minima() {
        let m2 = JointProbabilityMetrics {
            events: 100,
            brier: 0.20,
            log_loss: 0.50,
        };
        let m3 = JointProbabilityMetrics {
            events: 100,
            brier: 0.15,
            log_loss: 0.60,
        };
        assert_eq!(
            best_baseline_metrics([m2.clone(), m3.clone()]),
            (0.15, 0.50)
        );
        assert_eq!(best_baseline_metrics([m3.clone(), m2]), (0.15, 0.50));
        assert_eq!(best_baseline_metrics([m3.clone(), m3]), (0.15, 0.60));
    }
}

fn probability_metrics_labels(labels: &[bool], probabilities: &[f64]) -> JointProbabilityMetrics {
    let n = labels.len() as f64;
    JointProbabilityMetrics {
        events: labels.len(),
        brier: labels
            .iter()
            .zip(probabilities)
            .map(|(y, p)| (p - f64::from(*y)).powi(2))
            .sum::<f64>()
            / n,
        log_loss: labels
            .iter()
            .zip(probabilities)
            .map(|(y, p)| {
                let p = p.clamp(1e-6, 1.0 - 1e-6);
                if *y {
                    -p.ln()
                } else {
                    -(1.0 - p).ln()
                }
            })
            .sum::<f64>()
            / n,
    }
}
