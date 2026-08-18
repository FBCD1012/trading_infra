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

use crate::{
    event_contract::{EventContractPayoff, EventOutcome, SETTLEMENT_PRICE_PROTOCOL},
    features::poly_two_leg_time::SamplePhase,
    research::poly_two_leg_benchmark::{
        FusionBenchmarkExample, FusionBenchmarkFeaturesV1, fit_logistic_benchmark,
    },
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
    crate::storage::enforce_managed_storage_budget(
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

fn discover_sources(active_path: &Path) -> anyhow::Result<Vec<PathBuf>> {
    let parent = active_path.parent().unwrap_or_else(|| Path::new("."));
    let active_name = active_path
        .file_name()
        .and_then(|value| value.to_str())
        .with_context(|| format!("invalid markout path {}", active_path.display()))?;
    if !parent.exists() {
        return Ok(Vec::new());
    }
    let archive_prefix = format!("{active_name}.");
    let mut sources = std::fs::read_dir(parent)?
        .filter_map(Result::ok)
        .filter_map(|entry| {
            let path = entry.path();
            let name = path.file_name()?.to_str()?;
            if name == active_name {
                return Some((0_usize, path));
            }
            let suffix = name.strip_prefix(&archive_prefix)?;
            let numeric = suffix.strip_suffix(".gz").unwrap_or(suffix);
            Some((numeric.parse::<usize>().ok()?, path))
        })
        .collect::<Vec<_>>();
    sources.sort_by(|left, right| right.0.cmp(&left.0));
    Ok(sources.into_iter().map(|(_, path)| path).collect())
}

fn visit_source(
    path: &Path,
    visit: impl FnMut(
        Result<PolyTwoLegReportRow, PolyTwoLegParseRejectionReasonV1>,
    ) -> anyhow::Result<()>,
) -> anyhow::Result<()> {
    if path.extension().is_some_and(|extension| extension == "gz") {
        let mut child = Command::new("gzip")
            .args(["-cd"])
            .arg(path)
            .stdout(Stdio::piped())
            .spawn()
            .with_context(|| format!("failed to read gzip archive {}", path.display()))?;
        let stdout = child.stdout.take().context("gzip stdout unavailable")?;
        visit_reader(BufReader::new(stdout), path, visit)?;
        let status = child.wait()?;
        ensure!(status.success(), "gzip failed to read {}", path.display());
        return Ok(());
    }
    let file = File::open(path)?;
    visit_reader(BufReader::new(file), path, visit)
}

fn visit_reader<R: BufRead>(
    reader: R,
    path: &Path,
    mut visit: impl FnMut(
        Result<PolyTwoLegReportRow, PolyTwoLegParseRejectionReasonV1>,
    ) -> anyhow::Result<()>,
) -> anyhow::Result<()> {
    let mut lines = reader.lines();
    let Some(header) = lines.next().transpose()? else {
        return Ok(());
    };
    let columns = parse_line(&header);
    let indexes = columns
        .iter()
        .enumerate()
        .map(|(index, name)| (name.as_str(), index))
        .collect::<BTreeMap<_, _>>();
    for line in lines {
        let line = line.with_context(|| format!("failed to read {}", path.display()))?;
        if line.trim().is_empty() {
            continue;
        }
        let fields = parse_line(&line);
        visit(parse_row(&fields, &indexes))?;
    }
    Ok(())
}

fn parse_row(
    fields: &[String],
    indexes: &BTreeMap<&str, usize>,
) -> Result<PolyTwoLegReportRow, PolyTwoLegParseRejectionReasonV1> {
    use PolyTwoLegParseRejectionReasonV1 as Rejection;
    let field = |name: &str| {
        indexes
            .get(name)
            .and_then(|index| fields.get(*index))
            .map(String::as_str)
    };
    let required = |name: &str| field(name).ok_or(Rejection::MissingRequiredField);
    let schema = required("schema_version")?;
    if schema != "poly_two_leg_markout.v3" {
        return Err(Rejection::UnsupportedSchema);
    }
    let settlement_price_source = required("settlement_price_source")?;
    if settlement_price_source != "AggTradeLast" {
        return Err(Rejection::UnsupportedSettlementSource);
    }
    let settlement_price_protocol = required("settlement_price_protocol")?;
    if settlement_price_protocol != SETTLEMENT_PRICE_PROTOCOL {
        return Err(Rejection::UnsupportedSettlementProtocol);
    }
    let timely = required("timely")?
        .parse::<bool>()
        .map_err(|_| Rejection::InvalidRequiredField)?;
    let up_win = required("up_win")?
        .parse::<bool>()
        .map_err(|_| Rejection::InvalidRequiredField)?;
    let sample_time_ms =
        parse_time_ms(required("sample_time")?).ok_or(Rejection::InvalidRequiredField)?;
    let target_markout_ms = field("target_markout_time")
        .and_then(parse_time_ms)
        .unwrap_or(sample_time_ms + 600_000);
    let pricing_context = field("pricing_context_json")
        .filter(|value| !value.is_empty())
        .and_then(|value| serde_json::from_str::<serde_json::Value>(value).ok());
    Ok(PolyTwoLegReportRow {
        schema_version: schema.to_string(),
        settlement_price_source: settlement_price_source.to_string(),
        settlement_price_protocol: settlement_price_protocol.to_string(),
        sample_id: required("sample_id")?.to_string(),
        event_cluster_id: required("event_cluster_id")?.to_string(),
        sample_phase: required("sample_phase")?.to_string(),
        window_start_ms: pricing_context
            .as_ref()
            .and_then(|value| value.pointer("/base/window_start_ms"))
            .and_then(serde_json::Value::as_i64)
            .unwrap_or_else(|| sample_time_ms.div_euclid(600_000) * 600_000),
        sample_time_ms,
        target_markout_ms,
        timely,
        up_win,
        outcome: required("outcome")?.to_string(),
        up_result_r: required("up_result_r")?
            .parse()
            .map_err(|_| Rejection::InvalidRequiredField)?,
        active_leg_up_probability: parse_optional(field("active_leg_up_probability")),
        z_to_strike: parse_optional(field("z_to_strike")),
        remaining_volatility_bps: field("remaining_volatility_bps")
            .and_then(|value| value.parse().ok())
            .or_else(|| {
                pricing_context.as_ref().and_then(|value| {
                    value
                        .pointer("/base/remaining_volatility_bps")
                        .and_then(serde_json::Value::as_f64)
                })
            }),
        active_leg_quote_age_ms: field("active_leg_quote_age_ms")
            .and_then(|value| value.parse().ok()),
        active_leg_spread: parse_optional(field("active_leg_spread")),
        probability_change_10s: parse_optional(field("probability_change_10s")),
        probability_change_30s: parse_optional(field("probability_change_30s")),
        poly_path_up_probability: parse_optional(field("poly_path_up_probability")),
        poly_path_ready: field("poly_path_ready")
            .and_then(|value| value.parse().ok())
            .unwrap_or(false),
        binance_raw_up_probability: parse_optional(field("binance_raw_up_probability")),
        binance_fair_up_probability: parse_optional(field("binance_fair_up_probability")),
        binance_ready: field("binance_ready")
            .and_then(|value| value.parse().ok())
            .unwrap_or(false),
        fused_up_probability: parse_optional(field("fused_up_probability")),
        fused_ready: field("fused_ready")
            .and_then(|value| value.parse().ok())
            .unwrap_or(false),
        poly_backoff_level: field("poly_backoff_level").unwrap_or("").to_string(),
        fused_backoff_level: field("fused_backoff_level").unwrap_or("").to_string(),
        markov_model_version: field("markov_model_version").unwrap_or("").to_string(),
        binance_model_version: field("binance_model_version").unwrap_or("").to_string(),
        fusion_model_version: field("fusion_model_version").unwrap_or("").to_string(),
        protocol_version: field("protocol_version").unwrap_or("").to_string(),
        feature_version: field("feature_version").unwrap_or("").to_string(),
    })
}

fn chronological_partition(
    rows: &[PolyTwoLegReportRow],
    train_fraction: f64,
    training_event_count: Option<usize>,
) -> (
    Vec<PolyTwoLegReportRow>,
    Vec<PolyTwoLegReportRow>,
    Option<i64>,
) {
    if training_event_count.is_none() && train_fraction <= 0.0 {
        return (
            Vec::new(),
            rows.to_vec(),
            rows.iter().map(|row| row.sample_time_ms).min(),
        );
    }
    let mut events = BTreeMap::<&str, i64>::new();
    for row in rows {
        events
            .entry(row.event_cluster_id.as_str())
            .and_modify(|time| *time = (*time).min(row.sample_time_ms))
            .or_insert(row.sample_time_ms);
    }
    let mut events = events.into_iter().collect::<Vec<_>>();
    events.sort_by_key(|(_, time)| *time);
    let split = training_event_count
        .unwrap_or_else(|| (events.len() as f64 * train_fraction).floor() as usize)
        .min(events.len());
    let validation_ids = events[split..]
        .iter()
        .map(|(event_id, _)| *event_id)
        .collect::<BTreeSet<_>>();
    let training_ids = events[..split]
        .iter()
        .map(|(event_id, _)| *event_id)
        .collect::<BTreeSet<_>>();
    let training = rows
        .iter()
        .filter(|row| training_ids.contains(row.event_cluster_id.as_str()))
        .cloned()
        .collect::<Vec<_>>();
    let validation = rows
        .iter()
        .filter(|row| validation_ids.contains(row.event_cluster_id.as_str()))
        .cloned()
        .collect::<Vec<_>>();
    let validation_from_ms = validation.iter().map(|row| row.sample_time_ms).min();
    (training, validation, validation_from_ms)
}

fn event_weighted_up_rate(rows: &[PolyTwoLegReportRow]) -> Option<f64> {
    let outcomes = rows.iter().filter(|row| row.outcome != "FLAT").fold(
        BTreeMap::<&str, bool>::new(),
        |mut events, row| {
            events
                .entry(row.event_cluster_id.as_str())
                .or_insert(row.up_win);
            events
        },
    );
    mean(
        outcomes
            .into_values()
            .map(|up_win| if up_win { 1.0 } else { 0.0 }),
    )
}

fn logistic_predictions(
    training: &[PolyTwoLegReportRow],
    validation: &[PolyTwoLegReportRow],
) -> BTreeMap<String, f64> {
    let Some(training_through_ms) = training.iter().map(|row| row.target_markout_ms).max() else {
        return BTreeMap::new();
    };
    let training_examples = benchmark_examples(training);
    let validation_rows = validation
        .iter()
        .filter(|row| row.sample_time_ms > training_through_ms)
        .cloned()
        .collect::<Vec<_>>();
    let validation_examples = benchmark_examples(&validation_rows);
    fit_logistic_benchmark(&training_examples, &validation_examples)
        .unwrap_or_default()
        .into_iter()
        .map(|prediction| (prediction.observation_id, prediction.up_probability))
        .collect()
}

fn benchmark_examples(rows: &[PolyTwoLegReportRow]) -> Vec<FusionBenchmarkExample> {
    let mut sorted = rows.iter().collect::<Vec<_>>();
    sorted.sort_by_key(|row| (row.event_cluster_id.as_str(), row.sample_time_ms));
    sorted.into_iter().filter_map(benchmark_example).collect()
}

fn benchmark_example(row: &PolyTwoLegReportRow) -> Option<FusionBenchmarkExample> {
    if row.outcome == "FLAT" {
        return None;
    }
    let phase = parse_phase(&row.sample_phase)?;
    let poly = row
        .poly_path_ready
        .then_some(row.poly_path_up_probability)
        .flatten()?;
    let binance = row
        .binance_ready
        .then_some(row.binance_fair_up_probability)
        .flatten()?;
    Some(FusionBenchmarkExample {
        event_id: row.event_cluster_id.clone(),
        observation_id: row.sample_id.clone(),
        sample_time_ms: row.sample_time_ms,
        target_markout_ms: row.target_markout_ms,
        actual_up: row.up_win,
        features: FusionBenchmarkFeaturesV1 {
            sample_phase: phase,
            poly_up_probability: poly,
            binance_up_probability: binance,
            logit_probability_gap: probability_logit(poly) - probability_logit(binance),
            gap_change_10s: row.probability_change_10s?,
            gap_change_30s: row.probability_change_30s?,
            quote_age_ms: row.active_leg_quote_age_ms?,
            spread: row.active_leg_spread?,
            volatility_bucket: volatility_bucket(row.remaining_volatility_bps?),
        },
    })
}

fn volatility_bucket(remaining_volatility_bps: f64) -> u8 {
    [10.0, 20.0, 35.0, 60.0]
        .iter()
        .take_while(|boundary| remaining_volatility_bps >= **boundary)
        .count() as u8
}

fn parse_phase(value: &str) -> Option<SamplePhase> {
    match value {
        "M0" | "m0" => Some(SamplePhase::M0),
        "M3" | "m3" => Some(SamplePhase::M3),
        "M5" | "m5" => Some(SamplePhase::M5),
        "M8" | "m8" => Some(SamplePhase::M8),
        _ => None,
    }
}

fn probability_logit(probability: f64) -> f64 {
    let probability = probability.clamp(1e-6, 1.0 - 1e-6);
    (probability / (1.0 - probability)).ln()
}

fn channel_metrics(
    rows: &[PolyTwoLegReportRow],
    ece_bins: usize,
    probability: impl Fn(&PolyTwoLegReportRow) -> Option<f64>,
) -> ProbabilityChannelMetrics {
    let selected = rows
        .iter()
        .filter(|row| row.outcome != "FLAT")
        .filter_map(|row| probability(row).map(|probability| (row, probability)))
        .filter(|(_, probability)| probability.is_finite() && (0.0..=1.0).contains(probability))
        .collect::<Vec<_>>();
    if selected.is_empty() {
        return ProbabilityChannelMetrics::default();
    }
    let event_counts =
        selected
            .iter()
            .fold(BTreeMap::<&str, usize>::new(), |mut counts, (row, _)| {
                *counts.entry(row.event_cluster_id.as_str()).or_default() += 1;
                counts
            });
    let total_weight = event_counts.len() as f64;
    let mut brier = 0.0;
    let mut log_loss = 0.0;
    let mut bins = vec![(0.0_f64, 0.0_f64, 0.0_f64); ece_bins];
    for (row, probability) in &selected {
        let actual = f64::from(row.up_win);
        let weight = 1.0 / event_counts[row.event_cluster_id.as_str()] as f64;
        let probability = probability.clamp(1e-9, 1.0 - 1e-9);
        brier += weight * (probability - actual).powi(2);
        log_loss +=
            weight * -(actual * probability.ln() + (1.0 - actual) * (1.0 - probability).ln());
        let index = (probability * ece_bins as f64)
            .floor()
            .clamp(0.0, (ece_bins - 1) as f64) as usize;
        bins[index].0 += weight;
        bins[index].1 += weight * probability;
        bins[index].2 += weight * actual;
    }
    let ece = bins
        .iter()
        .filter(|(weight, _, _)| *weight > 0.0)
        .map(|(weight, predicted, actual)| {
            weight / total_weight * (predicted / weight - actual / weight).abs()
        })
        .sum();
    ProbabilityChannelMetrics {
        samples: selected.len(),
        independent_events: event_counts.len(),
        brier: Some(brier / total_weight),
        log_loss: Some(log_loss / total_weight),
        ece: Some(ece),
    }
}

#[derive(Debug, Clone)]
struct EdgePoint {
    event_id: String,
    sample_time_ms: i64,
    condition_r: f64,
    baseline_r: f64,
    edge_r: f64,
}

fn edge_points(rows: &[PolyTwoLegReportRow]) -> Vec<EdgePoint> {
    rows.iter()
        .filter_map(|row| {
            let fused = row
                .fused_ready
                .then_some(row.fused_up_probability)
                .flatten()?;
            let binance = row
                .binance_ready
                .then_some(row.binance_fair_up_probability)
                .flatten()?;
            let condition_r = realized_guidance_r(fused, &row.outcome, row.up_win)?;
            let baseline_r = realized_guidance_r(binance, &row.outcome, row.up_win).unwrap_or(0.0);
            Some(EdgePoint {
                event_id: row.event_cluster_id.clone(),
                sample_time_ms: row.sample_time_ms,
                condition_r,
                baseline_r,
                edge_r: condition_r - baseline_r,
            })
        })
        .collect()
}

fn realized_guidance_r(probability: f64, outcome: &str, up_win: bool) -> Option<f64> {
    let payoff = EventContractPayoff::standard();
    let up_threshold = payoff.break_even_probability();
    let down_threshold = 1.0 - up_threshold;
    if probability > up_threshold {
        Some(payoff.realized_r(if outcome == "FLAT" {
            EventOutcome::Loss
        } else if up_win {
            EventOutcome::Win
        } else {
            EventOutcome::Loss
        }))
    } else if probability < down_threshold {
        Some(payoff.realized_r(if outcome == "FLAT" || up_win {
            EventOutcome::Loss
        } else {
            EventOutcome::Win
        }))
    } else {
        None
    }
}

fn event_average_edges(points: &[EdgePoint]) -> Vec<f64> {
    let mut grouped = BTreeMap::<&str, Vec<f64>>::new();
    for point in points {
        grouped
            .entry(point.event_id.as_str())
            .or_default()
            .push(point.edge_r);
    }
    grouped
        .into_values()
        .filter_map(|values| mean(values))
        .collect()
}

fn event_average_condition_returns(points: &[EdgePoint]) -> Vec<f64> {
    let mut grouped = BTreeMap::<&str, Vec<f64>>::new();
    for point in points {
        grouped
            .entry(point.event_id.as_str())
            .or_default()
            .push(point.condition_r);
    }
    grouped
        .into_values()
        .filter_map(|values| mean(values))
        .collect()
}

fn positive_window_ratio(points: &[EdgePoint]) -> (usize, Option<f64>) {
    const TWO_HOURS_MS: i64 = 7_200_000;
    let mut windows = BTreeMap::<i64, Vec<f64>>::new();
    for point in points {
        windows
            .entry(point.sample_time_ms.div_euclid(TWO_HOURS_MS))
            .or_default()
            .push(point.edge_r);
    }
    let total = windows.len();
    if total == 0 {
        return (0, None);
    }
    let positive = windows
        .values()
        .filter(|values| mean(values.iter().copied()).is_some_and(|value| value > 0.0))
        .count();
    (total, Some(positive as f64 / total as f64))
}

fn lead_lag_summary(rows: &[PolyTwoLegReportRow]) -> (BTreeMap<String, usize>, usize, Option<f64>) {
    let mut grouped = BTreeMap::<&str, Vec<&PolyTwoLegReportRow>>::new();
    for row in rows {
        grouped
            .entry(row.event_cluster_id.as_str())
            .or_default()
            .push(row);
    }
    let mut counts = BTreeMap::new();
    let mut recovery_secs = Vec::new();
    for event_rows in grouped.values_mut() {
        event_rows.sort_by_key(|row| row.sample_time_ms);
        for pair in event_rows.windows(2) {
            let (Some(previous_poly), Some(current_poly), Some(previous_bn), Some(current_bn)) = (
                pair[0].poly_path_up_probability,
                pair[1].poly_path_up_probability,
                pair[0].binance_fair_up_probability,
                pair[1].binance_fair_up_probability,
            ) else {
                continue;
            };
            let poly_change = (current_poly - previous_poly).abs();
            let binance_change = (current_bn - previous_bn).abs();
            let label = if poly_change > binance_change + 0.02 {
                "PolyLeading"
            } else if binance_change > poly_change + 0.02 {
                "BinanceLeading"
            } else {
                "Synchronous"
            };
            *counts.entry(label.to_string()).or_default() += 1;
            if (current_poly - current_bn).abs() < (previous_poly - previous_bn).abs() {
                recovery_secs.push(
                    pair[1]
                        .sample_time_ms
                        .saturating_sub(pair[0].sample_time_ms) as f64
                        / 1_000.0,
                );
            }
        }
    }
    (counts, recovery_secs.len(), mean(recovery_secs.into_iter()))
}

fn bootstrap_interval(values: &[f64], iterations: usize) -> (Option<f64>, Option<f64>) {
    if values.is_empty() || iterations == 0 {
        return (None, None);
    }
    if values.len() == 1 {
        return (Some(values[0]), Some(values[0]));
    }
    let mut state = 0xd1b54a32d192ed03_u64 ^ values.len() as u64;
    let mut estimates = Vec::with_capacity(iterations);
    for _ in 0..iterations {
        let mut total = 0.0;
        for _ in 0..values.len() {
            state = state
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            total += values[(state as usize) % values.len()];
        }
        estimates.push(total / values.len() as f64);
    }
    estimates.sort_by(f64::total_cmp);
    (
        Some(quantile(&estimates, 0.025)),
        Some(quantile(&estimates, 0.975)),
    )
}

fn quantile(values: &[f64], probability: f64) -> f64 {
    let index = ((values.len() - 1) as f64 * probability).round() as usize;
    values[index.min(values.len() - 1)]
}

fn insert_version(versions: &mut BTreeMap<String, BTreeSet<String>>, channel: &str, version: &str) {
    if !version.is_empty() {
        versions
            .entry(channel.to_string())
            .or_default()
            .insert(version.to_string());
    }
}

fn parse_optional(value: Option<&str>) -> Option<f64> {
    value
        .filter(|value| !value.is_empty())
        .and_then(|value| value.parse::<f64>().ok())
        .filter(|value| value.is_finite())
}

fn parse_time_ms(value: &str) -> Option<i64> {
    value.parse::<i64>().ok().or_else(|| {
        DateTime::parse_from_rfc3339(value)
            .ok()
            .map(|value| value.timestamp_millis())
    })
}

fn mean(values: impl IntoIterator<Item = f64>) -> Option<f64> {
    let values = values.into_iter().collect::<Vec<_>>();
    (!values.is_empty()).then(|| values.iter().sum::<f64>() / values.len() as f64)
}

fn format_optional(value: Option<f64>) -> String {
    value
        .map(|value| format!("{value:+.4}"))
        .unwrap_or_else(|| "--".to_string())
}
