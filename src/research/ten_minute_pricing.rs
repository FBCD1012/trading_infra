use std::{
    collections::{BTreeMap, HashMap, HashSet},
    fs,
    io::{BufRead, BufReader},
    path::{Path, PathBuf},
    process::Command,
};

use anyhow::{Context, ensure};
use chrono::{DateTime, Utc};
use serde::Serialize;

use crate::{
    alpha::ten_minute_pricing::TenMinutePricingContextV1,
    event_contract::{EventContractPayoff, EventOutcome},
    storage::csv::parse_line,
};

const MARKOUT_SCHEMA_V1: &str = "ten_minute_pricing_markout.v1";
const MARKOUT_SCHEMA_V2: &str = "ten_minute_pricing_markout.v2";
const MARKOUT_SCHEMA_V3: &str = "ten_minute_pricing_markout.v3";
const MARKOUT_SCHEMA_V4: &str = "ten_minute_pricing_markout.v4";
const BREAK_EVEN_PROBABILITY: f64 = 1.0 / 1.8;

#[derive(Debug, Clone, PartialEq)]
pub struct PricingMarkoutRecord {
    pub sample_id: String,
    pub feature_version: Option<String>,
    pub protocol_hash: Option<String>,
    pub settlement_price_source: Option<String>,
    pub event_cluster_id: String,
    pub sample_time_ms: i64,
    pub target_markout_ms: i64,
    pub up_probability: f64,
    pub raw_structural_up_probability: Option<f64>,
    pub fair_up_probability: Option<f64>,
    pub up_win: bool,
    pub flat: bool,
    pub up_result_r: f64,
    pub calibrated: bool,
    pub shadow_actionable: bool,
    pub context: Option<TenMinutePricingContextV1>,
}

#[derive(Debug, Clone)]
pub struct LoadedTenMinutePricingMarkouts {
    pub input_rows: usize,
    pub accepted: Vec<PricingMarkoutRecord>,
    pub rejected_legacy_schema: usize,
    pub rejected_late: usize,
    pub rejected_incomplete: usize,
    pub rejected_inconsistent_contract: usize,
    pub rejected_protocol_mismatch: usize,
    pub rejected_settlement_source: usize,
}

#[derive(Debug, Clone, Copy, Serialize)]
pub struct TenMinutePricingReportConfig {
    pub train_fraction: f64,
    pub ece_bins: usize,
    pub bootstrap_iterations: usize,
    pub bootstrap_seed: u64,
}

impl Default for TenMinutePricingReportConfig {
    fn default() -> Self {
        Self {
            train_fraction: 0.7,
            ece_bins: 10,
            bootstrap_iterations: 2_000,
            bootstrap_seed: 0x544d_5031,
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct TenMinutePricingSegmentReport {
    pub rows: usize,
    pub calibrated_rows: usize,
    pub model_actionable_rows: usize,
    pub independent_events: usize,
    pub up_event_rate: f64,
    pub baseline_up_probability: f64,
    pub brier_score: f64,
    pub baseline_brier_score: f64,
    pub brier_skill_score: Option<f64>,
    pub log_loss: f64,
    pub ece: f64,
    pub actionable_rows: usize,
    pub directional_wins: usize,
    pub directional_win_rate: Option<f64>,
    pub expectancy_r: Option<f64>,
    pub path_actionable_rows: usize,
    pub path_directional_wins: usize,
    pub path_directional_accuracy: Option<f64>,
    pub entry_events: usize,
    pub entry_wins: usize,
    pub entry_win_rate: Option<f64>,
    pub entry_expectancy_r: Option<f64>,
    pub entry_bootstrap_ev_ci_low: Option<f64>,
    pub entry_bootstrap_ev_ci_high: Option<f64>,
    pub entry_two_hour_windows: usize,
    pub entry_positive_two_hour_windows: usize,
    pub entry_positive_two_hour_window_ratio: Option<f64>,
    pub bootstrap_ev_ci_low: Option<f64>,
    pub bootstrap_ev_ci_high: Option<f64>,
    pub two_hour_windows: usize,
    pub positive_two_hour_windows: usize,
    pub positive_two_hour_window_ratio: Option<f64>,
    pub phase_diagnostics: Vec<TenMinutePhaseDiagnostic>,
}

#[derive(Debug, Clone, Serialize)]
pub struct TenMinutePhaseDiagnostic {
    pub phase_minute: i64,
    pub observations: usize,
    pub actionable_path_observations: usize,
    pub actionable_path_wins: usize,
    pub actionable_path_accuracy: Option<f64>,
    pub current_side_observations: usize,
    pub current_side_wins: usize,
    pub current_side_accuracy: Option<f64>,
}

#[derive(Debug, Clone, Serialize)]
pub struct TenMinutePricingReport {
    pub schema_version: String,
    pub generated_at: DateTime<Utc>,
    pub config: TenMinutePricingReportConfig,
    pub validation_mode: String,
    pub rows: usize,
    pub duplicate_rows: usize,
    pub independent_events: usize,
    pub independent_up_events: usize,
    pub independent_down_events: usize,
    pub train: TenMinutePricingSegmentReport,
    pub evaluation: TenMinutePricingSegmentReport,
    pub promotion_ready: bool,
    pub promotion_blockers: Vec<String>,
}

pub fn load_ten_minute_pricing_markouts(
    path: &Path,
    max_markout_lag_ms: i64,
) -> anyhow::Result<LoadedTenMinutePricingMarkouts> {
    ensure!(
        max_markout_lag_ms >= 0,
        "maximum ten-minute markout lag must be non-negative"
    );
    if !path.exists() {
        return Ok(LoadedTenMinutePricingMarkouts {
            input_rows: 0,
            accepted: Vec::new(),
            rejected_legacy_schema: 0,
            rejected_late: 0,
            rejected_incomplete: 0,
            rejected_inconsistent_contract: 0,
            rejected_protocol_mismatch: 0,
            rejected_settlement_source: 0,
        });
    }
    let file = fs::File::open(path)
        .with_context(|| format!("failed to open ten-minute markouts {}", path.display()))?;
    let mut lines = BufReader::new(file).lines();
    let header = lines
        .next()
        .transpose()?
        .context("ten-minute markout CSV is empty")?;
    let columns = parse_line(&header);
    let indexes = columns
        .iter()
        .enumerate()
        .map(|(index, name)| (name.as_str(), index))
        .collect::<BTreeMap<_, _>>();
    let required = [
        "schema_version",
        "sample_id",
        "event_cluster_id",
        "sample_time",
        "target_markout_time",
        "lag_ms",
        "timely",
        "outcome",
        "up_result_r",
        "up_probability",
        "pricing_ready",
        "calibrated",
        "shadow_actionable",
    ];
    ensure!(
        required.iter().all(|name| indexes.contains_key(name)),
        "ten-minute markout CSV is missing required v1 columns"
    );

    let mut loaded = LoadedTenMinutePricingMarkouts {
        input_rows: 0,
        accepted: Vec::new(),
        rejected_legacy_schema: 0,
        rejected_late: 0,
        rejected_incomplete: 0,
        rejected_inconsistent_contract: 0,
        rejected_protocol_mismatch: 0,
        rejected_settlement_source: 0,
    };
    for line in lines {
        let fields = parse_line(&line?);
        if fields.iter().all(|field| field.trim().is_empty()) {
            continue;
        }
        loaded.input_rows += 1;
        let get = |name: &str| {
            indexes
                .get(name)
                .and_then(|index| fields.get(*index))
                .map(String::as_str)
        };
        let schema_version = get("schema_version");
        if !matches!(
            schema_version,
            Some(MARKOUT_SCHEMA_V1 | MARKOUT_SCHEMA_V2 | MARKOUT_SCHEMA_V3 | MARKOUT_SCHEMA_V4)
        ) {
            loaded.rejected_legacy_schema += 1;
            continue;
        }
        let Some(lag_ms) = get("lag_ms").and_then(|value| value.parse::<i64>().ok()) else {
            loaded.rejected_incomplete += 1;
            continue;
        };
        if get("timely").and_then(parse_bool) != Some(true)
            || lag_ms < 0
            || lag_ms > max_markout_lag_ms
        {
            loaded.rejected_late += 1;
            continue;
        }
        let record = (|| {
            let sample_id = nonempty(get("sample_id"))?.to_string();
            let feature_version = nonempty(get("feature_version")).map(str::to_string);
            let protocol_hash = nonempty(get("protocol_hash")).map(str::to_string);
            let settlement_price_source =
                nonempty(get("settlement_price_source")).map(str::to_string);
            let event_cluster_id = nonempty(get("event_cluster_id"))?.to_string();
            let sample_time_ms = parse_timestamp_ms(get("sample_time")?)?;
            let target_markout_ms = parse_timestamp_ms(get("target_markout_time")?)?;
            let up_probability = parse_probability(get("up_probability")?)?;
            let up_result_r = get("up_result_r")?.parse::<f64>().ok()?;
            let pricing_ready = parse_bool(get("pricing_ready")?)?;
            let calibrated = parse_bool(get("calibrated")?)?;
            let shadow_actionable = parse_bool(get("shadow_actionable")?)?;
            let raw_structural_up_probability = if matches!(
                schema_version,
                Some(MARKOUT_SCHEMA_V2 | MARKOUT_SCHEMA_V3 | MARKOUT_SCHEMA_V4)
            ) {
                get("raw_structural_up_probability")
                    .filter(|value| !value.trim().is_empty())
                    .and_then(parse_probability)
            } else if calibrated {
                None
            } else {
                Some(up_probability)
            };
            let fair_up_probability = if matches!(
                schema_version,
                Some(MARKOUT_SCHEMA_V2 | MARKOUT_SCHEMA_V3 | MARKOUT_SCHEMA_V4)
            ) {
                get("fair_up_probability")
                    .filter(|value| !value.trim().is_empty())
                    .and_then(parse_probability)
            } else if calibrated {
                Some(up_probability)
            } else {
                None
            };
            let context = get("context_json")
                .filter(|value| !value.trim().is_empty())
                .and_then(|value| serde_json::from_str(value).ok());
            if !pricing_ready || !up_result_r.is_finite() {
                return None;
            }
            let (up_win, flat) = match get("outcome")? {
                "WIN" => (true, false),
                "FLAT" => (false, true),
                "LOSS" => {
                    let flat = match (get("strike_price"), get("settlement_price")) {
                        (Some(strike), Some(settlement)) => {
                            let strike = strike.parse::<f64>().ok()?;
                            let settlement = settlement.parse::<f64>().ok()?;
                            strike.is_finite() && settlement.is_finite() && strike == settlement
                        }
                        _ => false,
                    };
                    (false, flat)
                }
                _ => return None,
            };
            Some(PricingMarkoutRecord {
                sample_id,
                feature_version,
                protocol_hash,
                settlement_price_source,
                event_cluster_id,
                sample_time_ms,
                target_markout_ms,
                up_probability,
                raw_structural_up_probability,
                fair_up_probability,
                up_win,
                flat,
                up_result_r,
                calibrated,
                shadow_actionable,
                context,
            })
        })();
        if let Some(record) = record {
            loaded.accepted.push(record);
        } else {
            loaded.rejected_incomplete += 1;
        }
    }
    let mut canonical_contracts = HashMap::<String, (i64, Option<f64>, bool, bool)>::new();
    let mut inconsistent_events = HashSet::new();
    for record in &loaded.accepted {
        let strike_price = record
            .context
            .as_ref()
            .and_then(|context| context.base.strike_price);
        let contract = (
            record.target_markout_ms,
            strike_price,
            record.up_win,
            record.flat,
        );
        if let Some(existing) = canonical_contracts.get(&record.event_cluster_id) {
            let strike_changed = existing
                .1
                .zip(strike_price)
                .is_some_and(|(left, right)| !same_contract_price(left, right));
            if existing.0 != contract.0
                || strike_changed
                || existing.2 != contract.2
                || existing.3 != contract.3
            {
                inconsistent_events.insert(record.event_cluster_id.clone());
            }
        } else {
            canonical_contracts.insert(record.event_cluster_id.clone(), contract);
        }
    }
    if !inconsistent_events.is_empty() {
        let before = loaded.accepted.len();
        loaded
            .accepted
            .retain(|record| !inconsistent_events.contains(&record.event_cluster_id));
        loaded.rejected_inconsistent_contract = before - loaded.accepted.len();
    }
    Ok(loaded)
}

pub fn load_ten_minute_pricing_markouts_for_protocol(
    path: &Path,
    max_markout_lag_ms: i64,
    expected_feature_version: &str,
    expected_protocol_hash: &str,
) -> anyhow::Result<LoadedTenMinutePricingMarkouts> {
    ensure!(
        !expected_feature_version.is_empty() && !expected_protocol_hash.is_empty(),
        "expected ten-minute feature version and protocol hash must be non-empty"
    );
    let mut loaded = load_ten_minute_pricing_markouts(path, max_markout_lag_ms)?;
    let before = loaded.accepted.len();
    loaded.accepted.retain(|record| {
        record.feature_version.as_deref() == Some(expected_feature_version)
            && record.protocol_hash.as_deref() == Some(expected_protocol_hash)
    });
    loaded.rejected_protocol_mismatch += before - loaded.accepted.len();
    let before = loaded.accepted.len();
    loaded
        .accepted
        .retain(|record| record.settlement_price_source.as_deref() == Some("AggTradeLast"));
    loaded.rejected_settlement_source += before - loaded.accepted.len();
    Ok(loaded)
}

fn same_contract_price(left: f64, right: f64) -> bool {
    let tolerance = left.abs().max(right.abs()).max(1.0) * 1e-10;
    (left - right).abs() <= tolerance
}

pub fn build_ten_minute_pricing_report(
    records: &[PricingMarkoutRecord],
    config: TenMinutePricingReportConfig,
) -> anyhow::Result<TenMinutePricingReport> {
    ensure!(
        (0.0..1.0).contains(&config.train_fraction),
        "train_fraction must be between 0 and 1"
    );
    ensure!(config.ece_bins > 0, "ece_bins must be positive");
    ensure!(
        config.bootstrap_iterations > 0,
        "bootstrap_iterations must be positive"
    );

    let mut event_groups = BTreeMap::<(i64, String), Vec<PricingMarkoutRecord>>::new();
    let mut event_time = HashMap::<String, i64>::new();
    let mut seen_samples = HashSet::new();
    for record in records {
        if !seen_samples.insert(record.sample_id.clone()) {
            continue;
        }
        let time = *event_time
            .entry(record.event_cluster_id.clone())
            .or_insert(record.target_markout_ms);
        event_groups
            .entry((time, record.event_cluster_id.clone()))
            .or_default()
            .push(record.clone());
    }
    let events = event_groups.into_values().collect::<Vec<_>>();
    ensure!(
        events.len() >= 2,
        "at least two independent ten-minute events are required"
    );
    let split = ((events.len() as f64) * config.train_fraction).floor() as usize;
    ensure!(
        split > 0 && split < events.len(),
        "insufficient independent events for chronological split"
    );
    let baseline_up_probability = unique_event_up_rate(&events[..split]);
    let (independent_up_events, independent_down_events) = independent_direction_counts(&events);
    let train = segment_report(
        &events[..split],
        baseline_up_probability,
        config.ece_bins,
        config.bootstrap_iterations,
        config.bootstrap_seed,
    );
    let evaluation = segment_report(
        &events[split..],
        baseline_up_probability,
        config.ece_bins,
        config.bootstrap_iterations,
        config.bootstrap_seed ^ 0x9e37_79b9,
    );
    let mut promotion_blockers = Vec::new();
    if events.len() < 500 {
        promotion_blockers.push(format!("independent_events_below_500:{}", events.len()));
    }
    if independent_up_events < 100 {
        promotion_blockers.push(format!(
            "independent_up_events_below_100:{independent_up_events}"
        ));
    }
    if independent_down_events < 100 {
        promotion_blockers.push(format!(
            "independent_down_events_below_100:{independent_down_events}"
        ));
    }
    if evaluation.calibrated_rows != evaluation.rows {
        promotion_blockers.push("evaluation_model_not_calibrated".to_string());
    }
    if evaluation.model_actionable_rows != evaluation.rows {
        promotion_blockers.push("evaluation_model_not_shadow_actionable".to_string());
    }
    if evaluation.brier_score >= evaluation.baseline_brier_score {
        promotion_blockers.push("no_oos_brier_improvement".to_string());
    }
    if evaluation.ece > 0.04 {
        promotion_blockers.push(format!("oos_ece_above_0.04:{:.6}", evaluation.ece));
    }
    if evaluation
        .entry_expectancy_r
        .is_none_or(|value| value <= 0.0)
    {
        promotion_blockers.push("oos_entry_expectancy_not_positive".to_string());
    }
    if evaluation
        .entry_bootstrap_ev_ci_low
        .is_none_or(|value| value <= 0.0)
    {
        promotion_blockers.push("oos_entry_bootstrap_ci_crosses_zero".to_string());
    }
    if evaluation
        .entry_positive_two_hour_window_ratio
        .is_none_or(|value| value < 0.6)
    {
        promotion_blockers.push("oos_entry_two_hour_stability_below_60pct".to_string());
    }

    Ok(TenMinutePricingReport {
        schema_version: "ten_minute_pricing_report.v2".to_string(),
        generated_at: Utc::now(),
        config,
        validation_mode: "rolling_chronological_holdout_not_frozen".to_string(),
        rows: seen_samples.len(),
        duplicate_rows: records.len().saturating_sub(seen_samples.len()),
        independent_events: events.len(),
        independent_up_events,
        independent_down_events,
        train,
        evaluation,
        promotion_ready: promotion_blockers.is_empty(),
        promotion_blockers,
    })
}

pub fn format_ten_minute_pricing_report(report: &TenMinutePricingReport) -> String {
    format!(
        "10分钟定价研究 | rows={} duplicate={} | 独立事件={} up={} down={} | train={:.1}% | validation={} | 可晋级={}\n训练段: {}\n样本外: {}\n阻断: {}",
        report.rows,
        report.duplicate_rows,
        report.independent_events,
        report.independent_up_events,
        report.independent_down_events,
        report.config.train_fraction * 100.0,
        report.validation_mode,
        report.promotion_ready,
        format_segment(&report.train),
        format_segment(&report.evaluation),
        if report.promotion_blockers.is_empty() {
            "无".to_string()
        } else {
            report.promotion_blockers.join(",")
        }
    )
}

pub fn write_ten_minute_pricing_report_compressed(
    report: &TenMinutePricingReport,
    output: impl AsRef<Path>,
) -> anyhow::Result<PathBuf> {
    let output = output.as_ref();
    if let Some(parent) = output.parent() {
        fs::create_dir_all(parent)?;
    }
    let temporary = PathBuf::from(format!("{}.tmp", output.display()));
    fs::write(&temporary, serde_json::to_vec_pretty(report)?)?;
    let status = Command::new("gzip")
        .args(["-1", "-f"])
        .arg(&temporary)
        .status()
        .with_context(|| format!("failed to start gzip for {}", temporary.display()))?;
    ensure!(status.success(), "gzip failed for {}", temporary.display());
    let compressed = PathBuf::from(format!("{}.gz", temporary.display()));
    fs::rename(&compressed, output)?;
    Ok(output.to_path_buf())
}

fn segment_report(
    events: &[Vec<PricingMarkoutRecord>],
    baseline_up_probability: f64,
    ece_bins: usize,
    bootstrap_iterations: usize,
    bootstrap_seed: u64,
) -> TenMinutePricingSegmentReport {
    let rows = events.iter().flatten().collect::<Vec<_>>();
    let actuals = rows
        .iter()
        .map(|record| if record.up_win { 1.0 } else { 0.0 })
        .collect::<Vec<_>>();
    let brier_score = mean(
        rows.iter()
            .zip(&actuals)
            .map(|(record, actual)| (record.up_probability - actual).powi(2)),
    );
    let baseline_brier_score = mean(
        actuals
            .iter()
            .map(|actual| (baseline_up_probability - actual).powi(2)),
    );
    let brier_skill_score =
        (baseline_brier_score > f64::EPSILON).then_some(1.0 - brier_score / baseline_brier_score);
    let log_loss = mean(rows.iter().zip(&actuals).map(|(record, actual)| {
        let probability = record.up_probability.clamp(1e-12, 1.0 - 1e-12);
        -(actual * probability.ln() + (1.0 - actual) * (1.0 - probability).ln())
    }));
    let ece = expected_calibration_error(&rows, ece_bins);

    let mut directional_results = Vec::new();
    let mut directional_wins = 0;
    let mut event_results = Vec::new();
    let mut entry_results = Vec::new();
    let mut two_hour = BTreeMap::<i64, Vec<f64>>::new();
    let mut entry_two_hour = BTreeMap::<i64, Vec<f64>>::new();
    for event in events {
        let mut results = Vec::new();
        for record in event {
            let result = directional_result(record);
            if let Some(result) = result {
                directional_wins += usize::from(result > 0.0);
                directional_results.push(result);
                results.push(result);
                two_hour
                    .entry(record.sample_time_ms.div_euclid(7_200_000))
                    .or_default()
                    .push(result);
            }
        }
        if !results.is_empty() {
            event_results.push(mean(results.into_iter()));
        }
        if let Some((record, result)) = first_actionable_result(event) {
            entry_results.push(result);
            entry_two_hour
                .entry(record.sample_time_ms.div_euclid(7_200_000))
                .or_default()
                .push(result);
        }
    }
    let expectancy_r =
        (!directional_results.is_empty()).then(|| mean(directional_results.iter().copied()));
    let directional_win_rate = (!directional_results.is_empty())
        .then(|| directional_wins as f64 / directional_results.len() as f64);
    let entry_wins = entry_results.iter().filter(|result| **result > 0.0).count();
    let entry_win_rate = (!entry_results.is_empty())
        .then(|| entry_wins as f64 / entry_results.len() as f64);
    let entry_expectancy_r =
        (!entry_results.is_empty()).then(|| mean(entry_results.iter().copied()));
    let (entry_bootstrap_ev_ci_low, entry_bootstrap_ev_ci_high) =
        bootstrap_mean_ci(&entry_results, bootstrap_iterations, bootstrap_seed ^ 0xa17e_0001);
    let entry_positive_two_hour_windows = entry_two_hour
        .values()
        .filter(|results| mean(results.iter().copied()) > 0.0)
        .count();
    let entry_positive_two_hour_window_ratio = (!entry_two_hour.is_empty()).then(|| {
        entry_positive_two_hour_windows as f64 / entry_two_hour.len() as f64
    });
    let (bootstrap_ev_ci_low, bootstrap_ev_ci_high) =
        bootstrap_mean_ci(&event_results, bootstrap_iterations, bootstrap_seed);
    let positive_two_hour_windows = two_hour
        .values()
        .filter(|results| mean(results.iter().copied()) > 0.0)
        .count();
    let positive_two_hour_window_ratio =
        (!two_hour.is_empty()).then(|| positive_two_hour_windows as f64 / two_hour.len() as f64);

    TenMinutePricingSegmentReport {
        rows: rows.len(),
        calibrated_rows: rows.iter().filter(|record| record.calibrated).count(),
        model_actionable_rows: rows
            .iter()
            .filter(|record| record.shadow_actionable)
            .count(),
        independent_events: events.len(),
        up_event_rate: unique_event_up_rate(events),
        baseline_up_probability,
        brier_score,
        baseline_brier_score,
        brier_skill_score,
        log_loss,
        ece,
        actionable_rows: directional_results.len(),
        directional_wins,
        directional_win_rate,
        expectancy_r,
        path_actionable_rows: directional_results.len(),
        path_directional_wins: directional_wins,
        path_directional_accuracy: directional_win_rate,
        entry_events: entry_results.len(),
        entry_wins,
        entry_win_rate,
        entry_expectancy_r,
        entry_bootstrap_ev_ci_low,
        entry_bootstrap_ev_ci_high,
        entry_two_hour_windows: entry_two_hour.len(),
        entry_positive_two_hour_windows,
        entry_positive_two_hour_window_ratio,
        bootstrap_ev_ci_low,
        bootstrap_ev_ci_high,
        two_hour_windows: two_hour.len(),
        positive_two_hour_windows,
        positive_two_hour_window_ratio,
        phase_diagnostics: build_phase_diagnostics(&rows),
    }
}

fn build_phase_diagnostics(rows: &[&PricingMarkoutRecord]) -> Vec<TenMinutePhaseDiagnostic> {
    [0_i64, 3, 5, 8]
        .into_iter()
        .map(|phase_minute| {
            let phase_rows = rows
                .iter()
                .copied()
                .filter(|record| sample_phase_minute(record) == phase_minute)
                .collect::<Vec<_>>();
            let path_results = phase_rows
                .iter()
                .filter_map(|record| directional_result(record))
                .collect::<Vec<_>>();
            let actionable_path_wins =
                path_results.iter().filter(|result| **result > 0.0).count();
            let current_side_results = phase_rows
                .iter()
                .filter_map(|record| {
                    let distance = record
                        .context
                        .as_ref()?
                        .base
                        .distance_to_strike_bps
                        .filter(|distance| distance.is_finite() && distance.abs() > f64::EPSILON)?;
                    Some((distance > 0.0) == record.up_win)
                })
                .collect::<Vec<_>>();
            let current_side_wins =
                current_side_results.iter().filter(|won| **won).count();
            TenMinutePhaseDiagnostic {
                phase_minute,
                observations: phase_rows.len(),
                actionable_path_observations: path_results.len(),
                actionable_path_wins,
                actionable_path_accuracy: (!path_results.is_empty()).then(|| {
                    actionable_path_wins as f64 / path_results.len() as f64
                }),
                current_side_observations: current_side_results.len(),
                current_side_wins,
                current_side_accuracy: (!current_side_results.is_empty()).then(|| {
                    current_side_wins as f64 / current_side_results.len() as f64
                }),
            }
        })
        .collect()
}

fn sample_phase_minute(record: &PricingMarkoutRecord) -> i64 {
    let window_start_ms = record.target_markout_ms.saturating_sub(600_000);
    record
        .sample_time_ms
        .saturating_sub(window_start_ms)
        .div_euclid(60_000)
}

fn first_actionable_result(
    event: &[PricingMarkoutRecord],
) -> Option<(&PricingMarkoutRecord, f64)> {
    event
        .iter()
        .filter_map(|record| directional_result(record).map(|result| (record, result)))
        .min_by_key(|(record, _)| record.sample_time_ms)
}

fn directional_result(record: &PricingMarkoutRecord) -> Option<f64> {
    let down_probability = 1.0 - record.up_probability;
    let payoff = EventContractPayoff::standard();
    if record.up_probability >= BREAK_EVEN_PROBABILITY {
        return Some(record.up_result_r);
    }
    if down_probability >= BREAK_EVEN_PROBABILITY {
        if record.flat {
            return Some(payoff.realized_r(EventOutcome::Flat));
        }
        return Some(payoff.realized_r(if record.up_win {
            EventOutcome::Loss
        } else {
            EventOutcome::Win
        }));
    }
    None
}

fn unique_event_up_rate(events: &[Vec<PricingMarkoutRecord>]) -> f64 {
    if events.is_empty() {
        return 0.5;
    }
    let up = events
        .iter()
        .filter(|event| event.first().is_some_and(|record| record.up_win))
        .count();
    up as f64 / events.len() as f64
}

fn independent_direction_counts(events: &[Vec<PricingMarkoutRecord>]) -> (usize, usize) {
    let mut up = 0;
    let mut down = 0;
    for event in events {
        let Some(record) = event.iter().min_by_key(|record| record.sample_time_ms) else {
            continue;
        };
        if record.up_probability >= BREAK_EVEN_PROBABILITY {
            up += 1;
        } else if 1.0 - record.up_probability >= BREAK_EVEN_PROBABILITY {
            down += 1;
        }
    }
    (up, down)
}

fn expected_calibration_error(rows: &[&PricingMarkoutRecord], bins: usize) -> f64 {
    if rows.is_empty() {
        return 0.0;
    }
    let mut bucketed = vec![Vec::<&PricingMarkoutRecord>::new(); bins];
    for record in rows {
        let index = ((record.up_probability * bins as f64).floor() as usize).min(bins - 1);
        bucketed[index].push(record);
    }
    bucketed
        .iter()
        .filter(|bucket| !bucket.is_empty())
        .map(|bucket| {
            let confidence = mean(bucket.iter().map(|record| record.up_probability));
            let frequency = mean(
                bucket
                    .iter()
                    .map(|record| if record.up_win { 1.0 } else { 0.0 }),
            );
            bucket.len() as f64 / rows.len() as f64 * (confidence - frequency).abs()
        })
        .sum()
}

fn bootstrap_mean_ci(
    values: &[f64],
    iterations: usize,
    mut state: u64,
) -> (Option<f64>, Option<f64>) {
    if values.is_empty() {
        return (None, None);
    }
    let mut means = Vec::with_capacity(iterations);
    for _ in 0..iterations {
        let sampled =
            (0..values.len()).map(|_| values[sample_index(&mut state, values.len())]);
        means.push(mean(sampled));
    }
    means.sort_by(f64::total_cmp);
    let low = ((means.len() - 1) as f64 * 0.025).floor() as usize;
    let high = ((means.len() - 1) as f64 * 0.975).ceil() as usize;
    (Some(means[low]), Some(means[high.min(means.len() - 1)]))
}

fn sample_index(state: &mut u64, len: usize) -> usize {
    (((splitmix64(state) as u128) * (len as u128)) >> 64) as usize
}

fn splitmix64(state: &mut u64) -> u64 {
    *state = state.wrapping_add(0x9e37_79b9_7f4a_7c15);
    let mut value = *state;
    value = (value ^ (value >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    value = (value ^ (value >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    value ^ (value >> 31)
}

fn mean(values: impl Iterator<Item = f64>) -> f64 {
    let mut total = 0.0;
    let mut count = 0usize;
    for value in values {
        total += value;
        count += 1;
    }
    if count == 0 {
        0.0
    } else {
        total / count as f64
    }
}

fn format_segment(segment: &TenMinutePricingSegmentReport) -> String {
    format!(
        "events={} rows={} | Brier={:.4} baseline={:.4} | logloss={:.4} ECE={:.4} | entries={}/{} entry_win={} entry_EV={} entry_CI={} entry_2h+={} | path_obs={}/{} path_acc={} path_EV={} path_CI={} path_2h+={} | phases={}",
        segment.independent_events,
        segment.rows,
        segment.brier_score,
        segment.baseline_brier_score,
        segment.log_loss,
        segment.ece,
        segment.entry_wins,
        segment.entry_events,
        segment
            .entry_win_rate
            .map(|value| format!("{:.1}%", value * 100.0))
            .unwrap_or_else(|| "--".to_string()),
        segment
            .entry_expectancy_r
            .map(|value| format!("{value:+.3}R"))
            .unwrap_or_else(|| "--".to_string()),
        segment
            .entry_bootstrap_ev_ci_low
            .zip(segment.entry_bootstrap_ev_ci_high)
            .map(|(low, high)| format!("[{low:+.3},{high:+.3}]"))
            .unwrap_or_else(|| "--".to_string()),
        segment
            .entry_positive_two_hour_window_ratio
            .map(|value| format!("{:.1}%", value * 100.0))
            .unwrap_or_else(|| "--".to_string()),
        segment.path_directional_wins,
        segment.path_actionable_rows,
        segment
            .path_directional_accuracy
            .map(|value| format!("{:.1}%", value * 100.0))
            .unwrap_or_else(|| "--".to_string()),
        segment
            .expectancy_r
            .map(|value| format!("{value:+.3}R"))
            .unwrap_or_else(|| "--".to_string()),
        segment
            .bootstrap_ev_ci_low
            .zip(segment.bootstrap_ev_ci_high)
            .map(|(low, high)| format!("[{low:+.3},{high:+.3}]"))
            .unwrap_or_else(|| "--".to_string()),
        segment
            .positive_two_hour_window_ratio
            .map(|value| format!("{:.1}%", value * 100.0))
            .unwrap_or_else(|| "--".to_string()),
        format_phase_diagnostics(&segment.phase_diagnostics),
    )
}

fn format_phase_diagnostics(phases: &[TenMinutePhaseDiagnostic]) -> String {
    phases
        .iter()
        .map(|phase| {
            format!(
                "M{} path={}/{}({}) side={}/{}({})",
                phase.phase_minute,
                phase.actionable_path_wins,
                phase.actionable_path_observations,
                phase
                    .actionable_path_accuracy
                    .map(|value| format!("{:.1}%", value * 100.0))
                    .unwrap_or_else(|| "--".to_string()),
                phase.current_side_wins,
                phase.current_side_observations,
                phase
                    .current_side_accuracy
                    .map(|value| format!("{:.1}%", value * 100.0))
                    .unwrap_or_else(|| "--".to_string()),
            )
        })
        .collect::<Vec<_>>()
        .join(";")
}

fn nonempty(value: Option<&str>) -> Option<&str> {
    value.filter(|value| !value.trim().is_empty())
}

fn parse_bool(value: &str) -> Option<bool> {
    match value.trim().to_ascii_lowercase().as_str() {
        "true" | "1" => Some(true),
        "false" | "0" => Some(false),
        _ => None,
    }
}

fn parse_probability(value: &str) -> Option<f64> {
    let value = value.parse::<f64>().ok()?;
    (value.is_finite() && (0.0..=1.0).contains(&value)).then_some(value)
}

fn parse_timestamp_ms(value: &str) -> Option<i64> {
    DateTime::parse_from_rfc3339(value)
        .ok()
        .map(|value| value.timestamp_millis())
        .or_else(|| value.parse().ok())
}

#[cfg(test)]
mod tests {
    use std::fs;

    use crate::{
        alpha::ten_minute_pricing::{
            TenMinuteCrossMarketFeaturesV1, TenMinuteOrderBookFeaturesV1, TenMinutePricingContextV1,
        },
        storage::csv::escape_field,
        types::TenMinuteBaseFeaturesV1,
    };

    use super::{
        PricingMarkoutRecord, TenMinutePricingReportConfig, build_ten_minute_pricing_report,
        bootstrap_mean_ci, directional_result, format_ten_minute_pricing_report,
        load_ten_minute_pricing_markouts, load_ten_minute_pricing_markouts_for_protocol,
    };

    fn records(events: usize, samples_per_event: usize) -> Vec<PricingMarkoutRecord> {
        let mut rows = Vec::new();
        for event in 0..events {
            let up_win = event % 2 == 0;
            for sample in 0..samples_per_event {
                rows.push(PricingMarkoutRecord {
                    sample_id: format!("sample-{event}-{sample}"),
                    feature_version: None,
                    protocol_hash: None,
                    settlement_price_source: None,
                    event_cluster_id: format!("event-{event}"),
                    sample_time_ms: event as i64 * 600_000 + sample as i64 * 60_000,
                    target_markout_ms: (event + 1) as i64 * 600_000,
                    up_probability: if up_win { 0.9 } else { 0.1 },
                    raw_structural_up_probability: None,
                    fair_up_probability: Some(if up_win { 0.9 } else { 0.1 }),
                    up_win,
                    flat: false,
                    up_result_r: if up_win { 0.8 } else { -1.0 },
                    calibrated: true,
                    shadow_actionable: true,
                    context: None,
                });
            }
        }
        rows
    }

    #[test]
    fn chronological_split_keeps_event_clusters_independent() {
        let mut input = records(10, 4);
        input.push(input[0].clone());
        let report = build_ten_minute_pricing_report(
            &input,
            TenMinutePricingReportConfig {
                train_fraction: 0.7,
                bootstrap_iterations: 200,
                ..Default::default()
            },
        )
        .expect("report");

        assert_eq!(report.independent_events, 10);
        assert_eq!(report.rows, 40);
        assert_eq!(report.duplicate_rows, 1);
        assert_eq!(report.train.independent_events, 7);
        assert_eq!(report.evaluation.independent_events, 3);
        assert_eq!(report.train.rows, 28);
        assert_eq!(report.evaluation.rows, 12);
    }

    #[test]
    fn strategy_metrics_freeze_the_first_actionable_sample_per_event() {
        let mut input = records(20, 4);
        let event_id = "event-10";
        let probabilities = [0.50, 0.30, 0.80, 0.80];
        for record in input
            .iter_mut()
            .filter(|record| record.event_cluster_id == event_id)
        {
            let sample = record
                .sample_id
                .rsplit('-')
                .next()
                .and_then(|value| value.parse::<usize>().ok())
                .expect("sample index");
            record.up_probability = probabilities[sample];
        }

        let report = build_ten_minute_pricing_report(
            &input,
            TenMinutePricingReportConfig {
                train_fraction: 0.5,
                bootstrap_iterations: 200,
                ..Default::default()
            },
        )
        .expect("report");

        assert_eq!(report.evaluation.entry_events, 10);
        assert_eq!(report.evaluation.entry_wins, 9);
        assert_eq!(report.evaluation.path_actionable_rows, 39);
        assert_eq!(report.evaluation.path_directional_wins, 38);
    }

    #[test]
    fn event_without_threshold_crossing_has_no_strategy_entry() {
        let mut input = records(20, 1);
        input
            .iter_mut()
            .find(|record| record.event_cluster_id == "event-10")
            .expect("evaluation event")
            .up_probability = 0.5;

        let report = build_ten_minute_pricing_report(
            &input,
            TenMinutePricingReportConfig {
                train_fraction: 0.5,
                bootstrap_iterations: 200,
                ..Default::default()
            },
        )
        .expect("report");

        assert_eq!(report.evaluation.independent_events, 10);
        assert_eq!(report.evaluation.entry_events, 9);
    }

    #[test]
    fn formatted_report_separates_entries_from_path_observations() {
        let report = build_ten_minute_pricing_report(
            &records(20, 4),
            TenMinutePricingReportConfig {
                train_fraction: 0.5,
                bootstrap_iterations: 200,
                ..Default::default()
            },
        )
        .expect("report");
        let output = format_ten_minute_pricing_report(&report);

        assert!(output.contains("entries="));
        assert!(output.contains("path_obs="));
        assert!(output.contains("rolling_chronological_holdout_not_frozen"));
        assert!(!output.contains("trades="));
    }

    #[test]
    fn promotion_uses_entry_payoff_not_repeated_path_payoff() {
        let mut input = records(20, 4);
        for record in input.iter_mut().filter(|record| {
            record
                .event_cluster_id
                .strip_prefix("event-")
                .and_then(|value| value.parse::<usize>().ok())
                .is_some_and(|event| event >= 10)
        }) {
            let sample = record
                .sample_id
                .rsplit('-')
                .next()
                .and_then(|value| value.parse::<usize>().ok())
                .expect("sample index");
            let correct_up_probability = if record.up_win { 0.9 } else { 0.1 };
            record.up_probability = if sample == 0 {
                1.0 - correct_up_probability
            } else {
                correct_up_probability
            };
        }

        let report = build_ten_minute_pricing_report(
            &input,
            TenMinutePricingReportConfig {
                train_fraction: 0.5,
                bootstrap_iterations: 200,
                ..Default::default()
            },
        )
        .expect("report");

        assert!(report.evaluation.expectancy_r.expect("path EV") > 0.0);
        assert!(report.evaluation.entry_expectancy_r.expect("entry EV") < 0.0);
        assert!(!report.promotion_ready);
        assert!(
            report
                .promotion_blockers
                .contains(&"oos_entry_expectancy_not_positive".to_string())
        );
    }

    #[test]
    fn report_separates_phase_paths_and_current_side_baseline() {
        let mut input = records(20, 4);
        let phases = [0_i64, 3, 5, 8];
        for record in &mut input {
            let sample = record
                .sample_id
                .rsplit('-')
                .next()
                .and_then(|value| value.parse::<usize>().ok())
                .expect("sample index");
            record.sample_time_ms =
                record.target_markout_ms - 600_000 + phases[sample] * 60_000;
            let event = record
                .event_cluster_id
                .strip_prefix("event-")
                .and_then(|value| value.parse::<usize>().ok())
                .expect("event index");
            let baseline_up = if event >= 10 && event < 12 {
                !record.up_win
            } else {
                record.up_win
            };
            let mut base = TenMinuteBaseFeaturesV1::default();
            base.distance_to_strike_bps = Some(if baseline_up { 5.0 } else { -5.0 });
            record.context = Some(TenMinutePricingContextV1 {
                schema_version: "ten_minute_pricing_context.v1".to_string(),
                generated_at_ms: record.sample_time_ms,
                base,
                order_book: TenMinuteOrderBookFeaturesV1::default(),
                cross_market: TenMinuteCrossMarketFeaturesV1::default(),
            });
        }

        let report = build_ten_minute_pricing_report(
            &input,
            TenMinutePricingReportConfig {
                train_fraction: 0.5,
                bootstrap_iterations: 200,
                ..Default::default()
            },
        )
        .expect("report");
        let phases = &report.evaluation.phase_diagnostics;

        assert_eq!(phases.len(), 4);
        assert_eq!(phases[0].phase_minute, 0);
        assert_eq!(phases[1].phase_minute, 3);
        assert_eq!(phases[2].phase_minute, 5);
        assert_eq!(phases[3].phase_minute, 8);
        assert_eq!(phases[3].current_side_observations, 10);
        assert_eq!(phases[3].current_side_wins, 8);
    }

    #[test]
    fn bootstrap_interval_does_not_collapse_for_heterogeneous_eight_events() {
        let values = [-1.0, -1.0, 0.8, 0.8, 0.8, 0.8, 0.8, 0.8];
        let (low, high) = bootstrap_mean_ci(&values, 2_000, 0x1234);

        assert!(low.expect("low") < high.expect("high"));
    }

    #[test]
    fn bootstrap_interval_does_not_collapse_for_heterogeneous_sixteen_events() {
        let mut values = vec![0.8; 16];
        values[0] = -1.0;
        values[1] = -1.0;
        let (low, high) = bootstrap_mean_ci(&values, 2_000, 0x5678);

        assert!(low.expect("low") < high.expect("high"));
    }

    #[test]
    fn uncalibrated_benchmark_can_be_measured_but_never_promoted() {
        let mut input = records(20, 1);
        for record in &mut input {
            record.calibrated = false;
            record.shadow_actionable = false;
        }

        let report = build_ten_minute_pricing_report(
            &input,
            TenMinutePricingReportConfig {
                train_fraction: 0.5,
                bootstrap_iterations: 100,
                ..Default::default()
            },
        )
        .expect("report");

        assert!(report.evaluation.brier_score < 0.02);
        assert!(!report.promotion_ready);
        assert!(
            report
                .promotion_blockers
                .contains(&"evaluation_model_not_calibrated".to_string())
        );
        assert!(
            report
                .promotion_blockers
                .contains(&"evaluation_model_not_shadow_actionable".to_string())
        );
    }

    #[test]
    fn report_computes_probability_and_event_payoff_metrics() {
        let report = build_ten_minute_pricing_report(
            &records(20, 1),
            TenMinutePricingReportConfig {
                train_fraction: 0.5,
                bootstrap_iterations: 500,
                ..Default::default()
            },
        )
        .expect("report");

        assert!(report.evaluation.brier_score < 0.02);
        assert!(report.evaluation.log_loss < 0.11);
        assert!(report.evaluation.ece < 0.11);
        assert_eq!(report.evaluation.actionable_rows, 10);
        assert!((report.evaluation.expectancy_r.expect("EV") - 0.8).abs() < 1e-12);
        assert!(report.evaluation.bootstrap_ev_ci_low.expect("CI") > 0.0);
        assert_eq!(report.evaluation.positive_two_hour_window_ratio, Some(1.0));
    }

    #[test]
    fn loader_rejects_legacy_late_and_incomplete_rows() {
        let path = std::env::temp_dir().join(format!(
            "ten-minute-pricing-report-{}-{}.csv",
            std::process::id(),
            chrono::Utc::now().timestamp_nanos_opt().unwrap_or_default()
        ));
        fs::write(
            &path,
            "schema_version,sample_id,event_cluster_id,sample_time,target_markout_time,lag_ms,timely,outcome,up_result_r,up_probability,pricing_ready,calibrated,shadow_actionable\n\
             ten_minute_pricing_markout.v1,s1,e1,1970-01-01T00:00:00.000Z,1970-01-01T00:10:00.000Z,1000,true,WIN,0.8,0.7,true,true,true\n\
             legacy.v0,s2,e2,1970-01-01T00:10:00.000Z,1970-01-01T00:20:00.000Z,1000,true,WIN,0.8,0.7,true,true,true\n\
             ten_minute_pricing_markout.v1,s3,e3,1970-01-01T00:20:00.000Z,1970-01-01T00:30:00.000Z,6000,false,INVALID_LATE,,0.7,true,true,true\n\
             ten_minute_pricing_markout.v1,s4,e4,1970-01-01T00:30:00.000Z,1970-01-01T00:40:00.000Z,1000,true,WIN,0.8,,true,true,true\n",
        )
        .expect("fixture");

        let loaded = load_ten_minute_pricing_markouts(&path, 5_000).expect("load");
        let _ = fs::remove_file(path);

        assert_eq!(loaded.accepted.len(), 1);
        assert_eq!(loaded.rejected_legacy_schema, 1);
        assert_eq!(loaded.rejected_late, 1);
        assert_eq!(loaded.rejected_incomplete, 1);
    }

    #[test]
    fn loader_recomputes_timeliness_from_current_max_lag() {
        let path = std::env::temp_dir().join(format!(
            "ten-minute-pricing-current-lag-{}-{}.csv",
            std::process::id(),
            chrono::Utc::now().timestamp_nanos_opt().unwrap_or_default()
        ));
        fs::write(
            &path,
            "schema_version,sample_id,event_cluster_id,sample_time,target_markout_time,lag_ms,timely,outcome,up_result_r,up_probability,pricing_ready,calibrated,shadow_actionable\n\
             ten_minute_pricing_markout.v1,s1,e1,1970-01-01T00:00:00.000Z,1970-01-01T00:10:00.000Z,4000,true,WIN,0.8,0.7,true,true,true\n",
        )
        .expect("fixture");

        let loaded = load_ten_minute_pricing_markouts(&path, 1_000).expect("load");
        let _ = fs::remove_file(path);

        assert!(loaded.accepted.is_empty());
        assert_eq!(loaded.rejected_late, 1);
    }

    #[test]
    fn loader_keeps_v4_provenance_and_probabilities_separate() {
        let path = std::env::temp_dir().join(format!(
            "ten-minute-pricing-v4-{}-{}.csv",
            std::process::id(),
            chrono::Utc::now().timestamp_nanos_opt().unwrap_or_default()
        ));
        fs::write(
            &path,
            "schema_version,feature_version,protocol_hash,sample_id,event_cluster_id,sample_time,target_markout_time,settlement_price_source,lag_ms,timely,outcome,up_result_r,raw_structural_up_probability,fair_up_probability,up_probability,pricing_ready,calibrated,shadow_actionable\n\
             ten_minute_pricing_markout.v4,feature-v4,protocol-v5,s1,e1,1970-01-01T00:00:00.000Z,1970-01-01T00:10:00.000Z,AggTradeLast,1000,true,WIN,0.8,0.55,0.67,0.67,true,true,false\n",
        )
        .expect("fixture");

        let loaded = load_ten_minute_pricing_markouts(&path, 5_000).expect("load");
        let _ = fs::remove_file(path);

        assert_eq!(loaded.accepted.len(), 1);
        assert_eq!(
            loaded.accepted[0].feature_version.as_deref(),
            Some("feature-v4")
        );
        assert_eq!(
            loaded.accepted[0].protocol_hash.as_deref(),
            Some("protocol-v5")
        );
        assert_eq!(
            loaded.accepted[0].settlement_price_source.as_deref(),
            Some("AggTradeLast")
        );
        assert_eq!(loaded.accepted[0].raw_structural_up_probability, Some(0.55));
        assert_eq!(loaded.accepted[0].fair_up_probability, Some(0.67));
        assert_eq!(loaded.accepted[0].up_probability, 0.67);
    }

    #[test]
    fn loader_rejects_every_row_from_inconsistent_event_contract() {
        let path = std::env::temp_dir().join(format!(
            "ten-minute-pricing-inconsistent-contract-{}-{}.csv",
            std::process::id(),
            chrono::Utc::now().timestamp_nanos_opt().unwrap_or_default()
        ));
        let make_context = |strike_price: f64| TenMinutePricingContextV1 {
            schema_version: "ten_minute_pricing_context.v1".to_string(),
            generated_at_ms: 1,
            base: TenMinuteBaseFeaturesV1 {
                ready: true,
                strike_price: Some(strike_price),
                ..Default::default()
            },
            order_book: TenMinuteOrderBookFeaturesV1::default(),
            cross_market: TenMinuteCrossMarketFeaturesV1::default(),
        };
        let first =
            escape_field(&serde_json::to_string(&make_context(100.0)).expect("first context JSON"));
        let second = escape_field(
            &serde_json::to_string(&make_context(101.0)).expect("second context JSON"),
        );
        fs::write(
            &path,
            format!(
                "schema_version,sample_id,event_cluster_id,sample_time,target_markout_time,lag_ms,timely,outcome,up_result_r,up_probability,pricing_ready,calibrated,shadow_actionable,context_json\n\
                 ten_minute_pricing_markout.v2,s1,e1,1970-01-01T00:00:00.000Z,1970-01-01T00:10:00.000Z,1000,true,WIN,0.8,0.7,true,true,false,{first}\n\
                 ten_minute_pricing_markout.v2,s2,e1,1970-01-01T00:03:00.000Z,1970-01-01T00:10:00.000Z,1000,true,LOSS,-1.0,0.3,true,true,false,{second}\n"
            ),
        )
        .expect("fixture");

        let loaded = load_ten_minute_pricing_markouts(&path, 5_000).expect("load");
        let _ = fs::remove_file(path);

        assert!(loaded.accepted.is_empty());
        assert_eq!(loaded.rejected_inconsistent_contract, 2);
    }

    #[test]
    fn loader_restores_optional_typed_context_when_present() {
        let path = std::env::temp_dir().join(format!(
            "ten-minute-pricing-context-{}-{}.csv",
            std::process::id(),
            chrono::Utc::now().timestamp_nanos_opt().unwrap_or_default()
        ));
        let context = TenMinutePricingContextV1 {
            schema_version: "ten_minute_pricing_context.v1".to_string(),
            generated_at_ms: 1,
            base: TenMinuteBaseFeaturesV1 {
                ready: true,
                z_to_strike: Some(0.25),
                ..Default::default()
            },
            order_book: TenMinuteOrderBookFeaturesV1::default(),
            cross_market: TenMinuteCrossMarketFeaturesV1::default(),
        };
        let context_json = escape_field(&serde_json::to_string(&context).expect("context JSON"));
        fs::write(
            &path,
            format!(
                "schema_version,sample_id,event_cluster_id,sample_time,target_markout_time,lag_ms,timely,outcome,up_result_r,up_probability,pricing_ready,calibrated,shadow_actionable,context_json\n\
                 ten_minute_pricing_markout.v1,s1,e1,1970-01-01T00:00:00.000Z,1970-01-01T00:10:00.000Z,1000,true,WIN,0.8,0.7,true,false,false,{context_json}\n"
            ),
        )
        .expect("fixture");

        let loaded = load_ten_minute_pricing_markouts(&path, 5_000).expect("load");
        let _ = fs::remove_file(path);

        let restored = loaded.accepted[0].context.as_ref().expect("typed context");
        assert_eq!(restored.base.z_to_strike, Some(0.25));
    }

    #[test]
    fn loader_preserves_explicit_and_legacy_flat_settlements() {
        let path = std::env::temp_dir().join(format!(
            "ten-minute-pricing-flat-{}-{}.csv",
            std::process::id(),
            chrono::Utc::now().timestamp_nanos_opt().unwrap_or_default()
        ));
        fs::write(
            &path,
            "schema_version,sample_id,event_cluster_id,sample_time,target_markout_time,lag_ms,timely,outcome,up_result_r,up_probability,pricing_ready,calibrated,shadow_actionable,strike_price,settlement_price\n\
             ten_minute_pricing_markout.v1,s1,e1,1970-01-01T00:00:00.000Z,1970-01-01T00:10:00.000Z,1000,true,FLAT,-1.0,0.5,true,false,false,100.0,100.0\n\
             ten_minute_pricing_markout.v1,s2,e2,1970-01-01T00:10:00.000Z,1970-01-01T00:20:00.000Z,1000,true,LOSS,-1.0,0.5,true,false,false,101.0,101.0\n",
        )
        .expect("fixture");

        let loaded = load_ten_minute_pricing_markouts(&path, 5_000).expect("load");
        let _ = fs::remove_file(path);

        assert_eq!(loaded.accepted.len(), 2);
        assert!(loaded.accepted.iter().all(|record| record.flat));
        assert!(loaded.accepted.iter().all(|record| !record.up_win));
    }

    #[test]
    fn flat_event_is_a_loss_for_down_direction_too() {
        let mut flat = records(1, 1).remove(0);
        flat.up_probability = 0.1;
        flat.up_win = false;
        flat.flat = true;
        flat.up_result_r = -1.0;

        assert_eq!(directional_result(&flat), Some(-1.0));
    }

    #[test]
    fn strict_loader_rejects_rows_from_another_feature_protocol() {
        let path = std::env::temp_dir().join(format!(
            "ten-minute-pricing-protocol-{}-{}.csv",
            std::process::id(),
            chrono::Utc::now().timestamp_nanos_opt().unwrap_or_default()
        ));
        fs::write(
            &path,
            "schema_version,feature_version,protocol_hash,sample_id,event_cluster_id,sample_time,target_markout_time,settlement_price_source,lag_ms,timely,outcome,up_result_r,up_probability,pricing_ready,calibrated,shadow_actionable\n\
             ten_minute_pricing_markout.v4,feature-v4,protocol-v5,s1,e1,1970-01-01T00:00:00.000Z,1970-01-01T00:10:00.000Z,AggTradeLast,1000,true,WIN,0.8,0.7,true,true,false\n\
             ten_minute_pricing_markout.v4,feature-v4,protocol-v5,s2,e2,1970-01-01T00:10:00.000Z,1970-01-01T00:20:00.000Z,ContinuousKlineLiveClose,1000,true,LOSS,-1.0,0.3,true,true,false\n",
        )
        .expect("fixture");

        let loaded = load_ten_minute_pricing_markouts_for_protocol(
            &path,
            5_000,
            "feature-v4",
            "protocol-v5",
        )
        .expect("strict load");
        let _ = fs::remove_file(path);

        assert_eq!(loaded.accepted.len(), 1);
        assert_eq!(loaded.accepted[0].sample_id, "s1");
        assert_eq!(loaded.rejected_protocol_mismatch, 0);
        assert_eq!(loaded.rejected_settlement_source, 1);
    }
}
