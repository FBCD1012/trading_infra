use super::{
    contracts::Outcome, dataset::RollingEntryRowV1, model::RollingEntryModelV1, training::fit,
};
use anyhow::{ensure, Result};
use serde::Serialize;
use std::collections::BTreeSet;

pub const BACKTEST_PROTOCOL: &str = "rolling_entry_walkforward.v1";
pub const EMBARGO_MS: i64 = 600_000;

#[derive(Clone, Debug, Serialize)]
pub struct ProbabilityMetrics {
    pub samples: usize,
    pub log_loss: f64,
    pub brier: f64,
    pub auc: Option<f64>,
    pub ece_10_bins: f64,
    pub accuracy: f64,
    pub confidence_56_samples: usize,
    pub confidence_56_accuracy: Option<f64>,
}

#[derive(Clone, Debug, Serialize)]
pub struct PathMetrics {
    pub mean_return_bps: f64,
    pub mean_mfe_bps: f64,
    pub mean_mae_bps: f64,
    pub reversal_through_entry_rate: f64,
}

#[derive(Clone, Debug, Serialize)]
pub struct BacktestPrediction {
    pub window_start_ms: i64,
    pub entry_event_ms: i64,
    pub target_event_ms: i64,
    pub actual_up: bool,
    pub baseline_probability: f64,
    pub short_probability: f64,
    pub multiscale_probability: f64,
    pub return_bps: f64,
    pub mfe_bps: f64,
    pub mae_bps: f64,
    pub favorable_then_crossed_entry: bool,
}

#[derive(Serialize)]
pub struct FoldBacktest {
    pub protocol: String,
    pub source_identity: String,
    pub test_start_ms: i64,
    pub trained_through_ms: i64,
    pub embargo_ms: i64,
    pub baseline: ProbabilityMetrics,
    pub short: ProbabilityMetrics,
    pub multiscale: ProbabilityMetrics,
    pub path: PathMetrics,
    pub predictions: Vec<BacktestPrediction>,
    pub short_model: RollingEntryModelV1,
    pub multiscale_model: RollingEntryModelV1,
    pub actionable: bool,
}

fn binary_label(row: &RollingEntryRowV1) -> Option<bool> {
    match row.path.outcome {
        Outcome::Up => Some(true),
        Outcome::Down => Some(false),
        Outcome::Flat => None,
    }
}

fn short_row(row: &RollingEntryRowV1) -> RollingEntryRowV1 {
    let mut short = row.clone();
    short.timeline_features.fill(0.0);
    short.candle_features.fill(0.0);
    short
}

pub fn probability_metrics(actual: &[bool], probabilities: &[f64]) -> Result<ProbabilityMetrics> {
    ensure!(
        !actual.is_empty()
            && actual.len() == probabilities.len()
            && probabilities
                .iter()
                .all(|p| p.is_finite() && (0.0..=1.0).contains(p)),
        "ROLLING_BACKTEST_METRIC_INPUT"
    );
    let n = actual.len() as f64;
    let log_loss = actual
        .iter()
        .zip(probabilities)
        .map(|(&up, &p)| -(if up { p } else { 1.0 - p }).max(1e-15).ln())
        .sum::<f64>()
        / n;
    let brier = actual
        .iter()
        .zip(probabilities)
        .map(|(&up, &p)| (p - f64::from(up)).powi(2))
        .sum::<f64>()
        / n;
    let accuracy = actual
        .iter()
        .zip(probabilities)
        .filter(|&(up, p)| *up == (*p >= 0.5))
        .count() as f64
        / n;
    let positives = actual.iter().filter(|&&up| up).count();
    let negatives = actual.len() - positives;
    let auc = if positives == 0 || negatives == 0 {
        None
    } else {
        let mut ordered = probabilities
            .iter()
            .copied()
            .zip(actual.iter().copied())
            .collect::<Vec<_>>();
        ordered.sort_by(|left, right| left.0.total_cmp(&right.0));
        let mut positive_rank_sum = 0.0;
        let mut index = 0;
        while index < ordered.len() {
            let mut end = index + 1;
            while end < ordered.len() && ordered[end].0 == ordered[index].0 {
                end += 1;
            }
            let average_rank = (index + 1 + end) as f64 / 2.0;
            positive_rank_sum +=
                average_rank * ordered[index..end].iter().filter(|row| row.1).count() as f64;
            index = end;
        }
        Some(
            (positive_rank_sum - (positives * (positives + 1) / 2) as f64)
                / (positives * negatives) as f64,
        )
    };
    let mut bins = [[0.0_f64; 3]; 10];
    for (&up, &p) in actual.iter().zip(probabilities) {
        let index = ((p * 10.0) as usize).min(9);
        bins[index][0] += 1.0;
        bins[index][1] += p;
        bins[index][2] += f64::from(up);
    }
    let ece_10_bins = bins
        .iter()
        .filter(|bin| bin[0] > 0.0)
        .map(|bin| (bin[1] - bin[2]).abs() / n)
        .sum();
    let selected = actual
        .iter()
        .zip(probabilities)
        .filter(|&(_, &p)| p.max(1.0 - p) >= 0.56)
        .collect::<Vec<_>>();
    let confidence_56_accuracy = (!selected.is_empty()).then(|| {
        selected
            .iter()
            .filter(|&&(up, p)| *up == (*p >= 0.5))
            .count() as f64
            / selected.len() as f64
    });
    Ok(ProbabilityMetrics {
        samples: actual.len(),
        log_loss,
        brier,
        auc,
        ece_10_bins,
        accuracy,
        confidence_56_samples: selected.len(),
        confidence_56_accuracy,
    })
}

pub fn evaluate_fold(
    source_identity: &str,
    training_rows: &[RollingEntryRowV1],
    test_rows: &[RollingEntryRowV1],
    test_start_ms: i64,
    min_leaf: usize,
) -> Result<FoldBacktest> {
    ensure!(
        !source_identity.is_empty()
            && !training_rows.is_empty()
            && !test_rows.is_empty()
            && min_leaf > 0,
        "ROLLING_BACKTEST_ARGUMENTS"
    );
    ensure!(
        training_rows
            .iter()
            .all(|row| row.target.event_time_ms <= test_start_ms - EMBARGO_MS),
        "ROLLING_BACKTEST_TRAINING_LEAK"
    );
    ensure!(
        test_rows
            .iter()
            .all(|row| row.identity.window_start_ms >= test_start_ms),
        "ROLLING_BACKTEST_TEST_RANGE"
    );
    let mut windows = BTreeSet::new();
    ensure!(
        training_rows
            .iter()
            .chain(test_rows)
            .all(|row| windows.insert(row.identity.window_start_ms)),
        "ROLLING_BACKTEST_DUPLICATE_WINDOW"
    );
    let trained_through_ms = training_rows
        .iter()
        .map(|row| row.target.event_time_ms)
        .max()
        .expect("nonempty");
    let short_training = training_rows.iter().map(short_row).collect::<Vec<_>>();
    let short_model = fit(
        &format!("{source_identity}:short"),
        &short_training,
        trained_through_ms,
        min_leaf,
    )?;
    let multiscale_model = fit(
        &format!("{source_identity}:multiscale"),
        training_rows,
        trained_through_ms,
        min_leaf,
    )?;

    let mut predictions = Vec::new();
    let mut actual = Vec::new();
    let mut baseline = Vec::new();
    let mut short = Vec::new();
    let mut multiscale = Vec::new();
    for row in test_rows {
        let Some(actual_up) = binary_label(row) else {
            continue;
        };
        let short_features = short_row(row).features();
        let short_probability = short_model
            .predict(&format!("{source_identity}:short"), &short_features)?
            .probability;
        let multiscale_probability = multiscale_model
            .predict(&format!("{source_identity}:multiscale"), &row.features())?
            .probability;
        actual.push(actual_up);
        baseline.push(row.fixed_window_probability);
        short.push(short_probability);
        multiscale.push(multiscale_probability);
        predictions.push(BacktestPrediction {
            window_start_ms: row.identity.window_start_ms,
            entry_event_ms: row.identity.entry.event_time_ms,
            target_event_ms: row.target.event_time_ms,
            actual_up,
            baseline_probability: row.fixed_window_probability,
            short_probability,
            multiscale_probability,
            return_bps: row.path.return_bps,
            mfe_bps: row.path.mfe_bps,
            mae_bps: row.path.mae_bps,
            favorable_then_crossed_entry: row.path.favorable_then_crossed_entry,
        });
    }
    ensure!(
        !predictions.is_empty(),
        "ROLLING_BACKTEST_NO_BINARY_TEST_ROWS"
    );
    let count = predictions.len() as f64;
    let path = PathMetrics {
        mean_return_bps: predictions.iter().map(|row| row.return_bps).sum::<f64>() / count,
        mean_mfe_bps: predictions.iter().map(|row| row.mfe_bps).sum::<f64>() / count,
        mean_mae_bps: predictions.iter().map(|row| row.mae_bps).sum::<f64>() / count,
        reversal_through_entry_rate: predictions
            .iter()
            .filter(|row| row.favorable_then_crossed_entry)
            .count() as f64
            / count,
    };
    Ok(FoldBacktest {
        protocol: BACKTEST_PROTOCOL.into(),
        source_identity: source_identity.into(),
        test_start_ms,
        trained_through_ms,
        embargo_ms: EMBARGO_MS,
        baseline: probability_metrics(&actual, &baseline)?,
        short: probability_metrics(&actual, &short)?,
        multiscale: probability_metrics(&actual, &multiscale)?,
        path,
        predictions,
        short_model,
        multiscale_model,
        actionable: false,
    })
}
