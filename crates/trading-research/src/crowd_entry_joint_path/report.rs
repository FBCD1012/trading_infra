use std::collections::{BTreeMap, HashMap};

use serde::{Deserialize, Serialize};

use trading_core::crowd_entry_joint_path_model::{
    JointPathCalibrationMethodV1, JointPathCalibrationStateV1, JointPathCalibrationV1,
    JointPathValidationMetricsV1,
};

use super::calibration::probability_metrics;
use super::calibration::{FoldPredictionV1, NestedCalibrationSelectionV1};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct V5ComparisonSampleV1 {
    pub signal_ts_ms: i64,
    pub target_ts_ms: i64,
    pub p_up: f64,
    pub event_up: bool,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub struct ArtifactAcceptanceConfigV1 {
    pub min_folds: usize,
    pub min_scored_samples: usize,
    pub material_improvement: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct JointPathFoldReportV1 {
    pub fold_index: usize,
    pub training_samples: usize,
    pub validation_samples: usize,
    pub raw_prediction_count: usize,
    pub calibrated_prediction_count: usize,
    pub calibration_trained_through_fold: Option<usize>,
    #[serde(default)]
    pub calibration_method: Option<JointPathCalibrationMethodV1>,
    #[serde(default)]
    pub calibration_inner_fold_count: usize,
    #[serde(default)]
    pub calibration_trained_through_target_ms: Option<i64>,
    #[serde(default)]
    pub calibration_selection_blockers: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct JointPathTrainingReportV1 {
    pub protocol_hash: String,
    #[serde(default)]
    pub configured_fold_count: usize,
    pub fold_reports: Vec<JointPathFoldReportV1>,
    pub oos_predictions: Vec<FoldPredictionV1>,
    pub validation: JointPathValidationMetricsV1,
    pub calibration: JointPathCalibrationV1,
    #[serde(default)]
    pub calibration_selection: NestedCalibrationSelectionV1,
    pub final_block_count: usize,
    pub replay: ReplayAnalysisV1,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provenance: Option<JointPathReportProvenanceV1>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ProbabilityMetricsReportV1 {
    pub sample_count: usize,
    pub brier: f64,
    pub log_loss: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ReplayObservationV1 {
    #[serde(default)]
    pub event_cluster_id: String,
    pub fold_index: usize,
    pub signal_ts_ms: i64,
    pub target_ts_ms: i64,
    pub raw_p_up: f64,
    pub calibrated_p_up: f64,
    pub event_up: bool,
    pub realized_volatility: f64,
    pub session: String,
    pub data_quality: f64,
    pub effective_neighbor_count: f64,
    pub valid_paths: usize,
    pub model_ready_delay_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SameTimestampComparisonV1 {
    pub required_v6_rows: usize,
    pub matched_rows: usize,
    pub missing_rows: usize,
    pub target_mismatch_rows: usize,
    pub outcome_mismatch_rows: usize,
    pub complete: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ReliabilityBinV1 {
    pub lower_bound: f64,
    pub upper_bound: f64,
    pub sample_count: usize,
    pub mean_probability: f64,
    pub observed_up_rate: f64,
    pub absolute_gap: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ConfidenceErrorV1 {
    pub threshold: f64,
    pub predictions_at_or_above_threshold: usize,
    pub wrong_predictions: usize,
    pub wrong_rate: Option<f64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MetricSliceV1 {
    pub dimension: String,
    pub key: String,
    pub metrics: ProbabilityMetricsReportV1,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DistributionSummaryV1 {
    pub sample_count: usize,
    pub min: Option<f64>,
    pub p50: Option<f64>,
    pub p95: Option<f64>,
    pub max: Option<f64>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReplayCoverageV1 {
    pub independent_event_count: usize,
    pub distinct_utc_days: usize,
    pub session_counts: BTreeMap<String, usize>,
    pub volatility_counts: BTreeMap<String, usize>,
    pub exact_pair_count: usize,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ReplayAnalysisV1 {
    pub baseline_brier: f64,
    pub raw_v6: Option<ProbabilityMetricsReportV1>,
    pub calibrated_v6: Option<ProbabilityMetricsReportV1>,
    pub v5_same_timestamp: Option<ProbabilityMetricsReportV1>,
    pub same_timestamp_v5: SameTimestampComparisonV1,
    pub reliability_bins: Vec<ReliabilityBinV1>,
    pub expected_calibration_error: Option<f64>,
    pub wrong_predictions_by_confidence: Vec<ConfidenceErrorV1>,
    pub slices: Vec<MetricSliceV1>,
    pub effective_neighbor_count: DistributionSummaryV1,
    pub valid_paths: DistributionSummaryV1,
    pub model_ready_to_freeze_delay_ms: DistributionSummaryV1,
    #[serde(default)]
    pub coverage: ReplayCoverageV1,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct JointPathReportProvenanceV1 {
    pub command: String,
    pub wall_time_ms: u64,
    pub candidate_artifact_sha256: String,
    pub source_sha256: BTreeMap<String, String>,
    pub git_commit: String,
}

pub fn build_replay_analysis(
    rows: &[ReplayObservationV1],
    v5_samples: &[V5ComparisonSampleV1],
) -> ReplayAnalysisV1 {
    let rows = independent_replay_rows(rows);
    let rows = rows.as_slice();
    let raw_v6 = metrics_report(rows.iter().map(|row| (row.raw_p_up, row.event_up)));
    let calibrated_v6 = metrics_report(rows.iter().map(|row| (row.calibrated_p_up, row.event_up)));
    let exact_v5 = v5_samples
        .iter()
        .map(|sample| ((sample.signal_ts_ms, sample.target_ts_ms), sample))
        .collect::<HashMap<_, _>>();
    let v5_by_signal = v5_samples.iter().fold(
        HashMap::<i64, Vec<&V5ComparisonSampleV1>>::new(),
        |mut map, sample| {
            map.entry(sample.signal_ts_ms).or_default().push(sample);
            map
        },
    );
    let mut aligned_v5 = Vec::new();
    let mut target_mismatch_rows = 0;
    let mut outcome_mismatch_rows = 0;
    for row in rows {
        match exact_v5.get(&(row.signal_ts_ms, row.target_ts_ms)) {
            Some(sample) if sample.event_up == row.event_up => {
                aligned_v5.push((sample.p_up, sample.event_up));
            }
            Some(_) => outcome_mismatch_rows += 1,
            None => {
                if v5_by_signal.get(&row.signal_ts_ms).is_some_and(|samples| {
                    samples
                        .iter()
                        .any(|sample| sample.target_ts_ms != row.target_ts_ms)
                }) {
                    target_mismatch_rows += 1;
                }
            }
        }
    }
    let matched_rows = aligned_v5.len();
    let missing_rows = rows.len().saturating_sub(matched_rows);
    let comparison_complete =
        matched_rows == rows.len() && target_mismatch_rows == 0 && outcome_mismatch_rows == 0;
    let v5_same_timestamp = comparison_complete
        .then(|| metrics_report(aligned_v5))
        .flatten();
    let coverage = replay_coverage(rows, matched_rows);
    let reliability_bins = reliability_bins(rows);
    let expected_calibration_error = (!rows.is_empty()).then(|| {
        reliability_bins
            .iter()
            .map(|bin| bin.absolute_gap * bin.sample_count as f64 / rows.len() as f64)
            .sum()
    });
    ReplayAnalysisV1 {
        baseline_brier: 0.25,
        raw_v6,
        calibrated_v6,
        v5_same_timestamp,
        same_timestamp_v5: SameTimestampComparisonV1 {
            required_v6_rows: rows.len(),
            matched_rows,
            missing_rows,
            target_mismatch_rows,
            outcome_mismatch_rows,
            complete: comparison_complete,
        },
        reliability_bins,
        expected_calibration_error,
        wrong_predictions_by_confidence: [0.65, 0.75, 0.90]
            .into_iter()
            .map(|threshold| confidence_error(rows, threshold))
            .collect(),
        slices: metric_slices(rows),
        effective_neighbor_count: distribution(rows.iter().map(|row| row.effective_neighbor_count)),
        valid_paths: distribution(rows.iter().map(|row| row.valid_paths as f64)),
        model_ready_to_freeze_delay_ms: distribution(
            rows.iter().map(|row| row.model_ready_delay_ms as f64),
        ),
        coverage,
    }
}

fn independent_replay_rows(rows: &[ReplayObservationV1]) -> Vec<ReplayObservationV1> {
    let mut earliest = BTreeMap::<String, &ReplayObservationV1>::new();
    for row in rows {
        let key = replay_event_key(row);
        match earliest.get_mut(&key) {
            Some(current) if row.signal_ts_ms < current.signal_ts_ms => *current = row,
            Some(_) => {}
            None => {
                earliest.insert(key, row);
            }
        }
    }
    earliest.into_values().cloned().collect()
}

fn replay_event_key(row: &ReplayObservationV1) -> String {
    if row.event_cluster_id.trim().is_empty() {
        format!("legacy:{}:{}", row.signal_ts_ms, row.target_ts_ms)
    } else {
        row.event_cluster_id.clone()
    }
}

fn replay_coverage(rows: &[ReplayObservationV1], exact_pair_count: usize) -> ReplayCoverageV1 {
    let mut utc_days = BTreeMap::<i64, ()>::new();
    let mut session_counts = BTreeMap::<String, usize>::new();
    let mut volatility_counts = BTreeMap::<String, usize>::new();
    for row in rows {
        utc_days.insert(row.signal_ts_ms.div_euclid(86_400_000), ());
        *session_counts.entry(row.session.clone()).or_default() += 1;
        *volatility_counts
            .entry(volatility_bucket(row.realized_volatility).to_owned())
            .or_default() += 1;
    }
    ReplayCoverageV1 {
        independent_event_count: rows.len(),
        distinct_utc_days: utc_days.len(),
        session_counts,
        volatility_counts,
        exact_pair_count,
    }
}

fn metrics_report(
    predictions: impl IntoIterator<Item = (f64, bool)>,
) -> Option<ProbabilityMetricsReportV1> {
    probability_metrics(predictions).map(|(brier, log_loss, sample_count)| {
        ProbabilityMetricsReportV1 {
            sample_count,
            brier,
            log_loss,
        }
    })
}

fn reliability_bins(rows: &[ReplayObservationV1]) -> Vec<ReliabilityBinV1> {
    (0..10)
        .filter_map(|index| {
            let lower_bound = index as f64 / 10.0;
            let upper_bound = (index + 1) as f64 / 10.0;
            let members = rows
                .iter()
                .filter(|row| {
                    row.calibrated_p_up >= lower_bound
                        && (index == 9 || row.calibrated_p_up < upper_bound)
                })
                .collect::<Vec<_>>();
            if members.is_empty() {
                return None;
            }
            let mean_probability =
                members.iter().map(|row| row.calibrated_p_up).sum::<f64>() / members.len() as f64;
            let observed_up_rate =
                members.iter().filter(|row| row.event_up).count() as f64 / members.len() as f64;
            Some(ReliabilityBinV1 {
                lower_bound,
                upper_bound,
                sample_count: members.len(),
                mean_probability,
                observed_up_rate,
                absolute_gap: (mean_probability - observed_up_rate).abs(),
            })
        })
        .collect()
}

fn confidence_error(rows: &[ReplayObservationV1], threshold: f64) -> ConfidenceErrorV1 {
    let eligible = rows
        .iter()
        .filter(|row| row.calibrated_p_up.max(1.0 - row.calibrated_p_up) >= threshold)
        .collect::<Vec<_>>();
    let wrong_predictions = eligible
        .iter()
        .filter(|row| (row.calibrated_p_up >= 0.5) != row.event_up)
        .count();
    ConfidenceErrorV1 {
        threshold,
        predictions_at_or_above_threshold: eligible.len(),
        wrong_predictions,
        wrong_rate: (!eligible.is_empty())
            .then(|| wrong_predictions as f64 / eligible.len() as f64),
    }
}

fn metric_slices(rows: &[ReplayObservationV1]) -> Vec<MetricSliceV1> {
    let mut grouped = BTreeMap::<(String, String), Vec<(f64, bool)>>::new();
    for row in rows {
        let volatility = volatility_bucket(row.realized_volatility);
        let quality = data_quality_bucket(row.data_quality);
        for (dimension, key) in [
            ("fold", row.fold_index.to_string()),
            ("regime", format!("{}:{volatility}", row.session)),
            (
                "direction",
                if row.event_up { "up" } else { "down" }.to_owned(),
            ),
            ("volatility", volatility.to_owned()),
            ("session", row.session.clone()),
            ("data_quality", quality.to_owned()),
        ] {
            grouped
                .entry((dimension.to_owned(), key))
                .or_default()
                .push((row.calibrated_p_up, row.event_up));
        }
    }
    grouped
        .into_iter()
        .filter_map(|((dimension, key), predictions)| {
            metrics_report(predictions).map(|metrics| MetricSliceV1 {
                dimension,
                key,
                metrics,
            })
        })
        .collect()
}

fn volatility_bucket(value: f64) -> &'static str {
    if value < 0.00075 {
        "low"
    } else if value < 0.0015 {
        "medium"
    } else {
        "high"
    }
}

fn data_quality_bucket(value: f64) -> &'static str {
    if value >= 0.9 {
        "high"
    } else if value >= 0.75 {
        "medium"
    } else {
        "low"
    }
}

fn distribution(values: impl IntoIterator<Item = f64>) -> DistributionSummaryV1 {
    let mut values = values
        .into_iter()
        .filter(|value| value.is_finite())
        .collect::<Vec<_>>();
    values.sort_by(f64::total_cmp);
    DistributionSummaryV1 {
        sample_count: values.len(),
        min: values.first().copied(),
        p50: quantile(&values, 0.50),
        p95: quantile(&values, 0.95),
        max: values.last().copied(),
    }
}

fn quantile(sorted: &[f64], quantile: f64) -> Option<f64> {
    if sorted.is_empty() {
        return None;
    }
    let index = ((sorted.len() - 1) as f64 * quantile).ceil() as usize;
    sorted.get(index).copied()
}

pub fn evaluate_artifact_acceptance(
    metrics: &JointPathValidationMetricsV1,
    fitted_calibration: Option<(f64, f64, usize)>,
    config: ArtifactAcceptanceConfigV1,
) -> JointPathCalibrationV1 {
    let selection = fitted_calibration.map(|(intercept, slope, fitted_sample_count)| {
        NestedCalibrationSelectionV1 {
            method: JointPathCalibrationMethodV1::Platt,
            intercept,
            slope,
            beta_log_one_minus_slope: 0.0,
            fitted_sample_count,
            selection_blockers: Vec::new(),
            ..NestedCalibrationSelectionV1::default()
        }
    });
    evaluate_artifact_acceptance_for_selection(metrics, selection.as_ref(), config)
}

pub fn evaluate_artifact_acceptance_for_selection(
    metrics: &JointPathValidationMetricsV1,
    selection: Option<&NestedCalibrationSelectionV1>,
    config: ArtifactAcceptanceConfigV1,
) -> JointPathCalibrationV1 {
    let mut blockers = Vec::new();
    let selected_method = selection
        .map(|selection| selection.method)
        .unwrap_or(JointPathCalibrationMethodV1::Identity);
    let fitted_transform = selection.is_none()
        || matches!(
            selected_method,
            JointPathCalibrationMethodV1::Platt | JointPathCalibrationMethodV1::Beta
        );
    let insufficient = metrics.fold_count < config.min_folds
        || metrics.scored_sample_count < config.min_scored_samples
        || selection.is_none()
        || metrics.raw_brier.is_none()
        || metrics.calibrated_brier.is_none()
        || metrics.raw_log_loss.is_none()
        || metrics.calibrated_log_loss.is_none();
    if metrics.fold_count < config.min_folds {
        blockers.push(format!(
            "effective scored folds {}/{}",
            metrics.fold_count, config.min_folds
        ));
    }
    if metrics.scored_sample_count < config.min_scored_samples {
        blockers.push(format!(
            "scored samples {}/{}",
            metrics.scored_sample_count, config.min_scored_samples
        ));
    }
    if selection.is_none() {
        blockers.push("calibration model is unavailable".to_owned());
    }
    match (
        metrics.raw_brier,
        metrics.calibrated_brier,
        metrics.raw_log_loss,
        metrics.calibrated_log_loss,
    ) {
        (Some(raw_brier), Some(calibrated_brier), Some(raw_log), Some(calibrated_log)) => {
            if fitted_transform && calibrated_brier > raw_brier {
                blockers.push("calibrated Brier is worse than raw Brier".to_owned());
            }
            if fitted_transform && calibrated_log > raw_log {
                blockers.push("calibrated log loss is worse than raw log loss".to_owned());
            }
            if fitted_transform
                && (raw_brier - calibrated_brier < config.material_improvement
                    || raw_log - calibrated_log < config.material_improvement)
            {
                blockers.push("calibration lacks material OOS improvement".to_owned());
            }
            if calibrated_brier >= metrics.baseline_brier {
                blockers.push("calibrated Brier does not beat the 0.5 baseline".to_owned());
            }
            match (metrics.v5_brier, metrics.v5_log_loss) {
                (Some(v5_brier), Some(v5_log)) => {
                    if calibrated_brier >= v5_brier || calibrated_log >= v5_log {
                        blockers.push("calibrated v6 does not beat v5 on both metrics".to_owned());
                    }
                }
                _ => blockers.push("v5 same-timestamp comparison is unavailable".to_owned()),
            }
        }
        _ => blockers.push("raw/calibrated OOS metrics are incomplete".to_owned()),
    }
    let selection = selection.cloned().unwrap_or_default();
    let state = if blockers.is_empty() {
        JointPathCalibrationStateV1::Accepted
    } else if insufficient {
        JointPathCalibrationStateV1::InsufficientData
    } else {
        JointPathCalibrationStateV1::Rejected
    };
    JointPathCalibrationV1 {
        state,
        method: selection.method,
        intercept: selection.intercept,
        slope: selection.slope,
        beta_log_one_minus_slope: selection.beta_log_one_minus_slope,
        fitted_sample_count: selection.fitted_sample_count,
        accepted_reason: (state == JointPathCalibrationStateV1::Accepted).then(|| match selection
            .method
        {
            JointPathCalibrationMethodV1::Identity => {
                "nested prior OOS retained raw probability; release gates passed".to_owned()
            }
            JointPathCalibrationMethodV1::Platt => {
                "nested prior OOS selected Platt; release gates passed".to_owned()
            }
            JointPathCalibrationMethodV1::Beta => {
                "nested prior OOS selected Beta; release gates passed".to_owned()
            }
        }),
        blockers,
    }
}
