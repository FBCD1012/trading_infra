use std::{
    collections::{BTreeMap, BTreeSet},
    fs::File,
    io::{BufRead, BufReader},
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

use anyhow::{Context, ensure};
use chrono::DateTime;
use serde::{Deserialize, Serialize};
use trading_core::bootstrap::iid_mean_ci_lcg_round;

use trading_core::{
    event_contract::{EventContractPayoff, EventOutcome, SETTLEMENT_PRICE_PROTOCOL},
    poly_two_leg_time::SamplePhase,
};

use crate::poly_two_leg_benchmark::{
    FusionBenchmarkExample, FusionBenchmarkFeaturesV1, fit_logistic_benchmark,
};
use trading_infra::storage::csv::parse_line;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PolyTwoLegReportRow {
    pub schema_version: String,
    pub settlement_price_source: String,
    pub settlement_price_protocol: String,
    pub sample_id: String,
    pub event_cluster_id: String,
    pub sample_phase: String,
    pub window_start_ms: i64,
    pub sample_time_ms: i64,
    pub target_markout_ms: i64,
    pub timely: bool,
    pub up_win: bool,
    pub outcome: String,
    pub up_result_r: f64,
    pub active_leg_up_probability: Option<f64>,
    pub z_to_strike: Option<f64>,
    pub remaining_volatility_bps: Option<f64>,
    pub active_leg_quote_age_ms: Option<i64>,
    pub active_leg_spread: Option<f64>,
    pub probability_change_10s: Option<f64>,
    pub probability_change_30s: Option<f64>,
    pub poly_path_up_probability: Option<f64>,
    pub poly_path_ready: bool,
    pub binance_raw_up_probability: Option<f64>,
    pub binance_fair_up_probability: Option<f64>,
    pub binance_ready: bool,
    pub fused_up_probability: Option<f64>,
    pub fused_ready: bool,
    pub poly_backoff_level: String,
    pub fused_backoff_level: String,
    pub markov_model_version: String,
    pub binance_model_version: String,
    pub fusion_model_version: String,
    pub protocol_version: String,
    pub feature_version: String,
}

impl PolyTwoLegReportRow {
    #[allow(clippy::too_many_arguments)]
    pub fn from_complete_event(
        event_cluster_id: &str,
        sample_phase: &str,
        sample_time_ms: i64,
        up_win: bool,
        poly_up_probability: f64,
        binance_up_probability: f64,
        fused_up_probability: f64,
    ) -> Self {
        let outcome = if up_win {
            EventOutcome::Win
        } else {
            EventOutcome::Loss
        };
        Self {
            schema_version: "poly_two_leg_markout.v3".to_string(),
            settlement_price_source: "AggTradeLast".to_string(),
            settlement_price_protocol: SETTLEMENT_PRICE_PROTOCOL.to_string(),
            sample_id: format!("{event_cluster_id}:{sample_phase}"),
            event_cluster_id: event_cluster_id.to_string(),
            sample_phase: sample_phase.to_string(),
            window_start_ms: sample_time_ms,
            sample_time_ms,
            target_markout_ms: sample_time_ms + 600_000,
            timely: true,
            up_win,
            outcome: if up_win { "WIN" } else { "LOSS" }.to_string(),
            up_result_r: EventContractPayoff::standard().realized_r(outcome),
            active_leg_up_probability: Some(poly_up_probability),
            z_to_strike: Some(0.0),
            remaining_volatility_bps: Some(20.0),
            active_leg_quote_age_ms: Some(100),
            active_leg_spread: Some(0.02),
            probability_change_10s: Some(0.0),
            probability_change_30s: Some(0.0),
            poly_path_up_probability: Some(poly_up_probability),
            poly_path_ready: true,
            binance_raw_up_probability: Some(binance_up_probability),
            binance_fair_up_probability: Some(binance_up_probability),
            binance_ready: true,
            fused_up_probability: Some(fused_up_probability),
            fused_ready: true,
            poly_backoff_level: "exact".to_string(),
            fused_backoff_level: "exact".to_string(),
            markov_model_version: "poly-test".to_string(),
            binance_model_version: "binance-test".to_string(),
            fusion_model_version: "fusion-test".to_string(),
            protocol_version: "poly-two-leg-time-v1".to_string(),
            feature_version: "poly-two-leg-context-v3-anchor".to_string(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PolyTwoLegParseRejectionReasonV1 {
    MissingRequiredField,
    UnsupportedSchema,
    UnsupportedSettlementSource,
    UnsupportedSettlementProtocol,
    InvalidRequiredField,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct LoadedPolyTwoLegMarkouts {
    pub rows: Vec<PolyTwoLegReportRow>,
    pub source_files: Vec<String>,
    pub input_rows: usize,
    pub rejected_rows: usize,
    pub rejection_counts: BTreeMap<PolyTwoLegParseRejectionReasonV1, usize>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PolyTwoLegReportConfig {
    pub train_fraction: f64,
    pub training_event_count: Option<usize>,
    pub ece_bins: usize,
    pub bootstrap_iterations: usize,
}

impl Default for PolyTwoLegReportConfig {
    fn default() -> Self {
        Self {
            train_fraction: 0.70,
            training_event_count: None,
            ece_bins: 10,
            bootstrap_iterations: 2_000,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ProbabilityChannelMetrics {
    pub samples: usize,
    pub independent_events: usize,
    pub brier: Option<f64>,
    pub log_loss: Option<f64>,
    pub ece: Option<f64>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct PhaseReadiness {
    pub rows: usize,
    pub poly_ready: usize,
    pub binance_ready: usize,
    pub fused_ready: usize,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct PolyTwoLegResearchReport {
    pub schema_version: String,
    pub source_files: Vec<String>,
    pub rows: usize,
    pub independent_events: usize,
    pub actionable_events: usize,
    pub validation_from_ms: Option<i64>,
    pub phase_readiness: BTreeMap<String, PhaseReadiness>,
    pub poly_metrics: ProbabilityChannelMetrics,
    pub binance_metrics: ProbabilityChannelMetrics,
    pub fused_metrics: ProbabilityChannelMetrics,
    pub base_rate_metrics: ProbabilityChannelMetrics,
    pub logistic_metrics: ProbabilityChannelMetrics,
    pub lead_lag_counts: BTreeMap<String, usize>,
    pub gap_recovery_count: usize,
    pub average_gap_recovery_secs: Option<f64>,
    pub condition_ev_r: Option<f64>,
    pub condition_ev_ci_lower_r: Option<f64>,
    pub condition_ev_ci_upper_r: Option<f64>,
    pub baseline_ev_r: Option<f64>,
    pub edge_vs_baseline_r: Option<f64>,
    pub edge_ci_lower_r: Option<f64>,
    pub edge_ci_upper_r: Option<f64>,
    pub two_hour_windows: usize,
    pub positive_edge_window_ratio: Option<f64>,
    pub backoff_usage: BTreeMap<String, usize>,
    pub model_versions: BTreeMap<String, Vec<String>>,
}

pub fn load_poly_two_leg_markouts(path: &Path) -> anyhow::Result<LoadedPolyTwoLegMarkouts> {
    let sources = discover_sources(path)?;
    let mut by_sample = BTreeMap::<String, PolyTwoLegReportRow>::new();
    let mut input_rows = 0;
    let mut rejected_rows = 0;
    let mut rejection_counts = BTreeMap::new();
    for source in &sources {
        visit_source(source, |row| {
            input_rows += 1;
            match row {
                Ok(row) => {
                    by_sample.insert(row.sample_id.clone(), row);
                }
                Err(reason) => {
                    rejected_rows += 1;
                    *rejection_counts.entry(reason).or_default() += 1;
                }
            }
            Ok(())
        })?;
    }
    let mut rows = by_sample.into_values().collect::<Vec<_>>();
    rows.sort_by_key(|row| row.sample_time_ms);
    Ok(LoadedPolyTwoLegMarkouts {
        rows,
        source_files: sources
            .iter()
            .map(|source| source.display().to_string())
            .collect(),
        input_rows,
        rejected_rows,
        rejection_counts,
    })
}

pub fn build_poly_two_leg_report(
    rows: &[PolyTwoLegReportRow],
    source_files: &[String],
    config: PolyTwoLegReportConfig,
) -> anyhow::Result<PolyTwoLegResearchReport> {
    ensure!(
        config.train_fraction >= 0.0 && config.train_fraction < 1.0,
        "train fraction must be inside [0, 1)"
    );
    ensure!(config.ece_bins > 0, "ECE bins must be positive");
    let eligible = rows
        .iter()
        .filter(|row| row.timely && matches!(row.outcome.as_str(), "WIN" | "LOSS" | "FLAT"))
        .cloned()
        .collect::<Vec<_>>();
    let (training, mut validation, _) = chronological_partition(
        &eligible,
        config.train_fraction,
        config.training_event_count,
    );
    if let Some(training_through_ms) = training.iter().map(|row| row.target_markout_ms).max() {
        let validation_event_start =
            validation
                .iter()
                .fold(BTreeMap::<String, i64>::new(), |mut events, row| {
                    events
                        .entry(row.event_cluster_id.clone())
                        .and_modify(|time| *time = (*time).min(row.sample_time_ms))
                        .or_insert(row.sample_time_ms);
                    events
                });
        validation.retain(|row| {
            validation_event_start
                .get(&row.event_cluster_id)
                .is_some_and(|start| *start > training_through_ms)
        });
    }
    let validation_from_ms = validation.iter().map(|row| row.sample_time_ms).min();
    let independent_events = validation
        .iter()
        .map(|row| row.event_cluster_id.as_str())
        .collect::<BTreeSet<_>>()
        .len();
    let mut phase_readiness = BTreeMap::new();
    let mut backoff_usage = BTreeMap::new();
    let mut model_versions = BTreeMap::<String, BTreeSet<String>>::new();
    for row in &validation {
        let phase = phase_readiness
            .entry(row.sample_phase.clone())
            .or_insert_with(PhaseReadiness::default);
        phase.rows += 1;
        phase.poly_ready += usize::from(row.poly_path_ready);
        phase.binance_ready += usize::from(row.binance_ready);
        phase.fused_ready += usize::from(row.fused_ready);
        if !row.poly_backoff_level.is_empty() {
            *backoff_usage
                .entry(format!("poly:{}", row.poly_backoff_level))
                .or_default() += 1;
        }
        if !row.fused_backoff_level.is_empty() {
            *backoff_usage
                .entry(format!("fusion:{}", row.fused_backoff_level))
                .or_default() += 1;
        }
        insert_version(&mut model_versions, "poly", &row.markov_model_version);
        insert_version(&mut model_versions, "binance", &row.binance_model_version);
        insert_version(&mut model_versions, "fusion", &row.fusion_model_version);
    }

    let poly_metrics = channel_metrics(&validation, config.ece_bins, |row| {
        row.poly_path_ready
            .then_some(row.poly_path_up_probability)
            .flatten()
    });
    let binance_metrics = channel_metrics(&validation, config.ece_bins, |row| {
        row.binance_ready
            .then_some(row.binance_fair_up_probability)
            .flatten()
    });
    let fused_metrics = channel_metrics(&validation, config.ece_bins, |row| {
        row.fused_ready
            .then_some(row.fused_up_probability)
            .flatten()
    });
    let base_rate_probability = event_weighted_up_rate(&training);
    let base_rate_metrics =
        channel_metrics(&validation, config.ece_bins, |_| base_rate_probability);
    let logistic_predictions = logistic_predictions(&training, &validation);
    let logistic_metrics = channel_metrics(&validation, config.ece_bins, |row| {
        logistic_predictions.get(&row.sample_id).copied()
    });
    let (lead_lag_counts, gap_recovery_count, average_gap_recovery_secs) =
        lead_lag_summary(&validation);
    let edge_points = edge_points(&validation);
    let actionable_events = edge_points
        .iter()
        .map(|point| point.event_id.as_str())
        .collect::<BTreeSet<_>>()
        .len();
    let condition_ev_r = mean(edge_points.iter().map(|point| point.condition_r));
    let baseline_ev_r = mean(edge_points.iter().map(|point| point.baseline_r));
    let edge_vs_baseline_r = mean(edge_points.iter().map(|point| point.edge_r));
    let event_edges = event_average_edges(&edge_points);
    let event_condition_returns = event_average_condition_returns(&edge_points);
    let (condition_ev_ci_lower_r, condition_ev_ci_upper_r) =
        bootstrap_interval(&event_condition_returns, config.bootstrap_iterations);
    let (edge_ci_lower_r, edge_ci_upper_r) =
        bootstrap_interval(&event_edges, config.bootstrap_iterations);
    let (two_hour_windows, positive_edge_window_ratio) = positive_window_ratio(&edge_points);
    Ok(PolyTwoLegResearchReport {
        schema_version: "poly-two-leg-report.v2".to_string(),
        source_files: source_files.to_vec(),
        rows: validation.len(),
        independent_events,
        actionable_events,
        validation_from_ms,
        phase_readiness,
        poly_metrics,
        binance_metrics,
        fused_metrics,
        base_rate_metrics,
        logistic_metrics,
        lead_lag_counts,
        gap_recovery_count,
        average_gap_recovery_secs,
        condition_ev_r,
        condition_ev_ci_lower_r,
        condition_ev_ci_upper_r,
        baseline_ev_r,
        edge_vs_baseline_r,
        edge_ci_lower_r,
        edge_ci_upper_r,
        two_hour_windows,
        positive_edge_window_ratio,
        backoff_usage,
        model_versions: model_versions
            .into_iter()
            .map(|(channel, versions)| (channel, versions.into_iter().collect()))
            .collect(),
    })
}

pub fn write_poly_two_leg_report_compressed(
    report: &PolyTwoLegResearchReport,
    output: &Path,
    budget_root: &Path,
    budget_bytes: u64,
) -> anyhow::Result<PathBuf> {
    let final_path = if output.extension().is_some_and(|value| value == "gz") {
        output.to_path_buf()
    } else {
        PathBuf::from(format!("{}.gz", output.display()))
    };
    let temporary = if final_path.extension().is_some_and(|value| value == "gz") {
        final_path.with_extension("")
    } else {
        output.to_path_buf()
    };
    trading_infra::storage::atomic_json::write_pretty_durable(&temporary, report)?;
    let status = Command::new("gzip")
        .arg("-f")
        .arg(&temporary)
        .status()
        .with_context(|| format!("failed to start gzip for {}", temporary.display()))?;
    ensure!(status.success(), "gzip failed for {}", temporary.display());
    ensure!(
        final_path.exists(),
        "compressed report was not created at {}",
        final_path.display()
    );
    trading_infra::storage::budget::enforce_managed_storage_budget(
        budget_root,
        budget_bytes,
        std::slice::from_ref(&final_path),
    )?;
    Ok(final_path)
}

pub fn format_poly_two_leg_report(report: &PolyTwoLegResearchReport) -> String {
    format!(
        "两腿概率报告 | 事件={} 行={} | Base/Poly/BN/Logistic/Fused Brier={}/{}/{}/{}/{} | EV={}R CI=[{}, {}] | Edge={}R CI=[{}, {}] | 2h正Edge占比={}",
        report.independent_events,
        report.rows,
        format_optional(report.base_rate_metrics.brier),
        format_optional(report.poly_metrics.brier),
        format_optional(report.binance_metrics.brier),
        format_optional(report.logistic_metrics.brier),
        format_optional(report.fused_metrics.brier),
        format_optional(report.condition_ev_r),
        format_optional(report.condition_ev_ci_lower_r),
        format_optional(report.condition_ev_ci_upper_r),
        format_optional(report.edge_vs_baseline_r),
        format_optional(report.edge_ci_lower_r),
        format_optional(report.edge_ci_upper_r),
        format_optional(report.positive_edge_window_ratio),
    )
}

mod loader;
mod metrics;

use loader::*;
use metrics::*;
