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

use trading_core::{
    event_contract::{EventContractPayoff, EventOutcome},
    ten_minute_context::TenMinutePricingContextV1,
};
use trading_infra::storage::csv::parse_line;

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

mod analytics;
mod loader;

use analytics::*;
pub use loader::{load_ten_minute_pricing_markouts, load_ten_minute_pricing_markouts_for_protocol};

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

#[cfg(test)]
mod tests {
    use std::fs;

    use trading_core::ten_minute_context::{
        TenMinuteBaseFeaturesV1, TenMinuteCrossMarketFeaturesV1, TenMinuteOrderBookFeaturesV1,
        TenMinutePricingContextV1,
    };
    use trading_infra::storage::csv::escape_field;

    use super::{
        PricingMarkoutRecord, TenMinutePricingReportConfig, bootstrap_mean_ci,
        build_ten_minute_pricing_report, directional_result, format_ten_minute_pricing_report,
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
            record.sample_time_ms = record.target_markout_ms - 600_000 + phases[sample] * 60_000;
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
