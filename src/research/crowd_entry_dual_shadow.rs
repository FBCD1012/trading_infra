use std::{
    collections::{BTreeMap, BTreeSet, HashMap, HashSet},
    fs::{self, File, OpenOptions},
    io::{BufRead, BufReader, BufWriter, Write},
    path::{Path, PathBuf},
    process::Command,
};

use anyhow::{Context, ensure};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use super::crowd_entry_joint_path::report::{
    ConfidenceErrorV1, DistributionSummaryV1, ProbabilityMetricsReportV1, ReliabilityBinV1,
};

pub const DUAL_SHADOW_HEALTH_SCHEMA_VERSION: &str = "crowd_entry_dual_shadow_health.v1";

const EVALUATIONS: &str = "dual_shadow_evaluations_v1.csv";
const FIRST_READY: &str = "dual_shadow_first_ready_v1.csv";
const COMPARISONS: &str = "dual_shadow_comparisons_v1.csv";
const SETTLEMENTS: &str = "dual_shadow_settlements_v1.csv";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DualShadowHealthCountsV1 {
    pub unique_opportunities: usize,
    pub unique_first_ready_freezes: usize,
    pub independent_scored_first_ready_events: usize,
    pub exact_paired_comparisons: usize,
    pub duplicate_rows: usize,
    pub late_settlements: usize,
    pub flat_settlements: usize,
    pub missing_settlements: usize,
    pub timestamp_mismatches: usize,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DualShadowModelHealthV1 {
    pub selected: Option<ProbabilityMetricsReportV1>,
    pub raw: Option<ProbabilityMetricsReportV1>,
    pub calibrated: Option<ProbabilityMetricsReportV1>,
    pub reliability_bins: Vec<ReliabilityBinV1>,
    pub expected_calibration_error: Option<f64>,
    pub confidence_errors: Vec<ConfidenceErrorV1>,
    pub readiness_delay_ms: DistributionSummaryV1,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DualShadowPairedHealthV1 {
    pub selected_v5: Option<ProbabilityMetricsReportV1>,
    pub selected_v6: Option<ProbabilityMetricsReportV1>,
    pub raw_v5: Option<ProbabilityMetricsReportV1>,
    pub raw_v6: Option<ProbabilityMetricsReportV1>,
    pub calibrated_v5: Option<ProbabilityMetricsReportV1>,
    pub calibrated_v6: Option<ProbabilityMetricsReportV1>,
    pub readiness_delay_difference_ms: DistributionSummaryV1,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DualShadowCoverageV1 {
    pub distinct_utc_days: usize,
    pub session_counts: BTreeMap<String, usize>,
    pub volatility_counts: BTreeMap<String, usize>,
    pub direction_counts: BTreeMap<String, usize>,
    pub data_quality_counts: BTreeMap<String, usize>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DualShadowTimelinessV1 {
    pub evaluation_rows: usize,
    pub ready_evaluation_rows: usize,
    pub settlement_rows: usize,
    pub timely_settlement_rows: usize,
    pub settlement_timeliness_ratio: Option<f64>,
    pub evaluation_latency_ms: DistributionSummaryV1,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DualShadowGateV1 {
    pub ready: bool,
    pub blockers: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DualShadowHealthReportV1 {
    pub schema_version: String,
    pub generated_at_ms: i64,
    pub collection_start_ms: Option<i64>,
    pub collection_end_ms: Option<i64>,
    pub collection_span_ms: i64,
    pub counts: DualShadowHealthCountsV1,
    pub coverage: DualShadowCoverageV1,
    pub timeliness: DualShadowTimelinessV1,
    pub v5: DualShadowModelHealthV1,
    pub v6: DualShadowModelHealthV1,
    pub paired: DualShadowPairedHealthV1,
    pub pilot_72h: DualShadowGateV1,
    pub promotion_14d: DualShadowGateV1,
    pub source_sha256: BTreeMap<String, String>,
    pub git_commit: String,
}

#[derive(Debug, Clone)]
struct EvaluationRow {
    opportunity_id: String,
    model: String,
    observed_at_ms: i64,
    readiness: String,
    raw_p_up: Option<f64>,
    calibrated_p_up: Option<f64>,
    evaluation_latency_ms: u64,
    session: String,
    volatility_bucket: String,
    data_quality: f64,
}

#[derive(Debug, Clone)]
struct FreezeRow {
    settlement_id: String,
    opportunity_id: String,
    model: String,
    signal_ts_ms: i64,
    target_ts_ms: i64,
    p_up: f64,
}

#[derive(Debug, Clone)]
struct ComparisonRow {
    settlement_id: String,
    opportunity_id: String,
    signal_ts_ms: i64,
    target_ts_ms: i64,
    v5_p_up: f64,
    v6_p_up: f64,
}

#[derive(Debug, Clone)]
struct SettlementRow {
    opportunity_id: String,
    freeze_kind: String,
    signal_ts_ms: i64,
    target_ts_ms: i64,
    timely: bool,
    actual_up: Option<bool>,
    v5_p_up: Option<f64>,
    v6_p_up: Option<f64>,
}

#[derive(Debug, Clone, Copy)]
struct Prediction {
    probability: f64,
    event_up: bool,
}

pub fn build_dual_shadow_health_report(
    input_dir: &Path,
    generated_at_ms: i64,
) -> anyhow::Result<DualShadowHealthReportV1> {
    ensure!(input_dir.is_dir(), "dual-shadow input directory is missing");
    let paths = [EVALUATIONS, FIRST_READY, COMPARISONS, SETTLEMENTS]
        .into_iter()
        .map(|name| (name, input_dir.join(name)))
        .collect::<Vec<_>>();
    let source_sha256 = paths
        .iter()
        .map(|(name, path)| {
            let bytes = fs::read(path)
                .with_context(|| format!("read dual-shadow source {}", path.display()))?;
            Ok((
                (*name).to_owned(),
                format!("sha256:{:x}", Sha256::digest(bytes)),
            ))
        })
        .collect::<anyhow::Result<BTreeMap<_, _>>>()?;

    let (evaluations, evaluation_duplicates) = load_evaluations(&input_dir.join(EVALUATIONS))?;
    let (freezes, freeze_duplicates) = load_freezes(&input_dir.join(FIRST_READY))?;
    let (comparisons, comparison_duplicates) = load_comparisons(&input_dir.join(COMPARISONS))?;
    let (settlements, settlement_duplicates) = load_settlements(&input_dir.join(SETTLEMENTS))?;
    let duplicate_rows =
        evaluation_duplicates + freeze_duplicates + comparison_duplicates + settlement_duplicates;
    let settlement_by_id = settlements
        .iter()
        .map(|(id, row)| (id.as_str(), row))
        .collect::<HashMap<_, _>>();
    let evaluation_by_frame = evaluations
        .values()
        .map(|row| {
            (
                (
                    row.opportunity_id.as_str(),
                    row.model.as_str(),
                    row.observed_at_ms,
                ),
                row,
            )
        })
        .collect::<HashMap<_, _>>();

    let mut missing_settlements = 0;
    let mut timestamp_mismatches = 0;
    let mut scored_first_ready = Vec::<(&FreezeRow, &SettlementRow)>::new();
    for freeze in freezes.values() {
        match settlement_by_id.get(freeze.settlement_id.as_str()) {
            None => missing_settlements += 1,
            Some(settlement) => {
                if settlement.opportunity_id != freeze.opportunity_id
                    || settlement.signal_ts_ms != freeze.signal_ts_ms
                    || settlement.target_ts_ms != freeze.target_ts_ms
                    || settlement.freeze_kind != format!("{}_first_ready", freeze.model)
                {
                    timestamp_mismatches += 1;
                } else if settlement.timely && settlement.actual_up.is_some() {
                    scored_first_ready.push((freeze, *settlement));
                }
            }
        }
    }
    let mut exact_pairs = Vec::<(&ComparisonRow, &SettlementRow)>::new();
    for comparison in comparisons.values() {
        match settlement_by_id.get(comparison.settlement_id.as_str()) {
            None => missing_settlements += 1,
            Some(settlement) => {
                if settlement.opportunity_id != comparison.opportunity_id
                    || settlement.signal_ts_ms != comparison.signal_ts_ms
                    || settlement.target_ts_ms != comparison.target_ts_ms
                    || settlement.freeze_kind != "comparison"
                {
                    timestamp_mismatches += 1;
                } else if settlement.timely && settlement.actual_up.is_some() {
                    exact_pairs.push((comparison, *settlement));
                }
            }
        }
    }

    let late_settlements = settlements.values().filter(|row| !row.timely).count();
    let flat_settlements = settlements
        .values()
        .filter(|row| row.timely && row.actual_up.is_none())
        .count();
    let opportunity_ids = evaluations
        .values()
        .map(|row| row.opportunity_id.as_str())
        .chain(freezes.values().map(|row| row.opportunity_id.as_str()))
        .chain(comparisons.values().map(|row| row.opportunity_id.as_str()))
        .collect::<BTreeSet<_>>();

    let v5_predictions = model_predictions("v5", &scored_first_ready, &evaluation_by_frame);
    let v6_predictions = model_predictions("v6", &scored_first_ready, &evaluation_by_frame);
    let v5_delays = readiness_delays("v5", &evaluations, &freezes);
    let v6_delays = readiness_delays("v6", &evaluations, &freezes);
    let paired_delay_differences = paired_delay_differences(&evaluations, &freezes);
    let coverage = coverage(&evaluations, &scored_first_ready);
    let paired = paired_health(&exact_pairs, &evaluation_by_frame, paired_delay_differences);

    let timestamps = evaluations
        .values()
        .map(|row| row.observed_at_ms)
        .chain(freezes.values().map(|row| row.signal_ts_ms))
        .chain(comparisons.values().map(|row| row.signal_ts_ms))
        .collect::<Vec<_>>();
    let collection_start_ms = timestamps.iter().min().copied();
    let collection_end_ms = timestamps.iter().max().copied();
    let collection_span_ms = collection_end_ms
        .zip(collection_start_ms)
        .map_or(0, |(end, start)| end.saturating_sub(start));
    let counts = DualShadowHealthCountsV1 {
        unique_opportunities: opportunity_ids.len(),
        unique_first_ready_freezes: freezes.len(),
        independent_scored_first_ready_events: scored_first_ready
            .iter()
            .map(|(freeze, _)| freeze.opportunity_id.as_str())
            .collect::<HashSet<_>>()
            .len(),
        exact_paired_comparisons: exact_pairs.len(),
        duplicate_rows,
        late_settlements,
        flat_settlements,
        missing_settlements,
        timestamp_mismatches,
    };
    let timeliness = DualShadowTimelinessV1 {
        evaluation_rows: evaluations.len(),
        ready_evaluation_rows: evaluations
            .values()
            .filter(|row| row.readiness == "ready")
            .count(),
        settlement_rows: settlements.len(),
        timely_settlement_rows: settlements.values().filter(|row| row.timely).count(),
        settlement_timeliness_ratio: (!settlements.is_empty()).then(|| {
            settlements.values().filter(|row| row.timely).count() as f64 / settlements.len() as f64
        }),
        evaluation_latency_ms: distribution(
            evaluations
                .values()
                .map(|row| row.evaluation_latency_ms as f64)
                .collect(),
        ),
    };
    let v5 = model_health(v5_predictions, v5_delays);
    let v6 = model_health(v6_predictions, v6_delays);
    let pilot_72h = health_gate(
        72 * 3_600_000,
        30,
        20,
        2,
        2,
        &counts,
        &coverage,
        &timeliness,
        collection_span_ms,
        false,
        &v5,
        &v6,
        &paired,
    );
    let promotion_14d = health_gate(
        14 * 86_400_000,
        200,
        200,
        3,
        3,
        &counts,
        &coverage,
        &timeliness,
        collection_span_ms,
        true,
        &v5,
        &v6,
        &paired,
    );
    Ok(DualShadowHealthReportV1 {
        schema_version: DUAL_SHADOW_HEALTH_SCHEMA_VERSION.to_owned(),
        generated_at_ms,
        collection_start_ms,
        collection_end_ms,
        collection_span_ms,
        counts,
        coverage,
        timeliness,
        v5,
        v6,
        paired,
        pilot_72h,
        promotion_14d,
        source_sha256,
        git_commit: git_commit()?,
    })
}

pub fn persist_dual_shadow_health_report_atomic(
    output: &Path,
    report: &DualShadowHealthReportV1,
) -> anyhow::Result<()> {
    if let Some(parent) = output.parent() {
        fs::create_dir_all(parent)
            .with_context(|| format!("create dual-shadow report directory {}", parent.display()))?;
    }
    let temporary = PathBuf::from(format!("{}.tmp", output.display()));
    let file = OpenOptions::new()
        .create(true)
        .truncate(true)
        .write(true)
        .open(&temporary)
        .with_context(|| format!("open temporary dual-shadow report {}", temporary.display()))?;
    let mut writer = BufWriter::new(file);
    serde_json::to_writer_pretty(&mut writer, report)?;
    writer.write_all(b"\n")?;
    writer.flush()?;
    writer.get_ref().sync_all()?;
    fs::rename(&temporary, output).with_context(|| {
        format!(
            "replace dual-shadow report {} -> {}",
            temporary.display(),
            output.display()
        )
    })?;
    Ok(())
}

fn model_predictions(
    model: &str,
    rows: &[(&FreezeRow, &SettlementRow)],
    evaluations: &HashMap<(&str, &str, i64), &EvaluationRow>,
) -> (Vec<Prediction>, Vec<Prediction>, Vec<Prediction>) {
    let mut selected = Vec::new();
    let mut raw = Vec::new();
    let mut calibrated = Vec::new();
    for (freeze, settlement) in rows.iter().filter(|(freeze, _)| freeze.model == model) {
        let event_up = settlement.actual_up.expect("scored row has outcome");
        selected.push(Prediction {
            probability: freeze.p_up,
            event_up,
        });
        if let Some(evaluation) =
            evaluations.get(&(freeze.opportunity_id.as_str(), model, freeze.signal_ts_ms))
        {
            if let Some(probability) = evaluation.raw_p_up {
                raw.push(Prediction {
                    probability,
                    event_up,
                });
            }
            if let Some(probability) = evaluation.calibrated_p_up {
                calibrated.push(Prediction {
                    probability,
                    event_up,
                });
            }
        }
    }
    (selected, raw, calibrated)
}

fn model_health(
    predictions: (Vec<Prediction>, Vec<Prediction>, Vec<Prediction>),
    readiness_delays: Vec<f64>,
) -> DualShadowModelHealthV1 {
    let (selected, raw, calibrated) = predictions;
    let reliability_bins = reliability_bins(&selected);
    let expected_calibration_error = ece(&reliability_bins, selected.len());
    DualShadowModelHealthV1 {
        selected: metrics(&selected),
        raw: metrics(&raw),
        calibrated: metrics(&calibrated),
        reliability_bins,
        expected_calibration_error,
        confidence_errors: [0.65, 0.75, 0.90]
            .into_iter()
            .map(|threshold| confidence_error(&selected, threshold))
            .collect(),
        readiness_delay_ms: distribution(readiness_delays),
    }
}

fn paired_health(
    pairs: &[(&ComparisonRow, &SettlementRow)],
    evaluations: &HashMap<(&str, &str, i64), &EvaluationRow>,
    delay_differences: Vec<f64>,
) -> DualShadowPairedHealthV1 {
    let mut selected_v5 = Vec::new();
    let mut selected_v6 = Vec::new();
    let mut raw_v5 = Vec::new();
    let mut raw_v6 = Vec::new();
    let mut calibrated_v5 = Vec::new();
    let mut calibrated_v6 = Vec::new();
    for (comparison, settlement) in pairs {
        let event_up = settlement.actual_up.expect("paired row has outcome");
        selected_v5.push(Prediction {
            probability: settlement.v5_p_up.unwrap_or(comparison.v5_p_up),
            event_up,
        });
        selected_v6.push(Prediction {
            probability: settlement.v6_p_up.unwrap_or(comparison.v6_p_up),
            event_up,
        });
        for (model, raw, calibrated) in [
            ("v5", &mut raw_v5, &mut calibrated_v5),
            ("v6", &mut raw_v6, &mut calibrated_v6),
        ] {
            if let Some(evaluation) = evaluations.get(&(
                comparison.opportunity_id.as_str(),
                model,
                comparison.signal_ts_ms,
            )) {
                if let Some(probability) = evaluation.raw_p_up {
                    raw.push(Prediction {
                        probability,
                        event_up,
                    });
                }
                if let Some(probability) = evaluation.calibrated_p_up {
                    calibrated.push(Prediction {
                        probability,
                        event_up,
                    });
                }
            }
        }
    }
    DualShadowPairedHealthV1 {
        selected_v5: metrics(&selected_v5),
        selected_v6: metrics(&selected_v6),
        raw_v5: metrics(&raw_v5),
        raw_v6: metrics(&raw_v6),
        calibrated_v5: metrics(&calibrated_v5),
        calibrated_v6: metrics(&calibrated_v6),
        readiness_delay_difference_ms: distribution(delay_differences),
    }
}

fn readiness_delays(
    model: &str,
    evaluations: &BTreeMap<String, EvaluationRow>,
    freezes: &BTreeMap<String, FreezeRow>,
) -> Vec<f64> {
    let opened = evaluations.values().fold(HashMap::new(), |mut map, row| {
        map.entry(row.opportunity_id.as_str())
            .and_modify(|current: &mut i64| *current = (*current).min(row.observed_at_ms))
            .or_insert(row.observed_at_ms);
        map
    });
    freezes
        .values()
        .filter(|freeze| freeze.model == model)
        .filter_map(|freeze| {
            opened
                .get(freeze.opportunity_id.as_str())
                .map(|opened| freeze.signal_ts_ms.saturating_sub(*opened) as f64)
        })
        .collect()
}

fn paired_delay_differences(
    evaluations: &BTreeMap<String, EvaluationRow>,
    freezes: &BTreeMap<String, FreezeRow>,
) -> Vec<f64> {
    let _ = evaluations;
    let mut by_opportunity = HashMap::<&str, (Option<i64>, Option<i64>)>::new();
    for freeze in freezes.values() {
        let entry = by_opportunity
            .entry(freeze.opportunity_id.as_str())
            .or_default();
        if freeze.model == "v5" {
            entry.0 = Some(freeze.signal_ts_ms);
        } else if freeze.model == "v6" {
            entry.1 = Some(freeze.signal_ts_ms);
        }
    }
    by_opportunity
        .into_values()
        .filter_map(|(v5, v6)| v5.zip(v6).map(|(v5, v6)| v6.saturating_sub(v5) as f64))
        .collect()
}

fn coverage(
    evaluations: &BTreeMap<String, EvaluationRow>,
    scored: &[(&FreezeRow, &SettlementRow)],
) -> DualShadowCoverageV1 {
    let mut earliest = BTreeMap::<&str, &EvaluationRow>::new();
    for row in evaluations.values() {
        earliest
            .entry(row.opportunity_id.as_str())
            .and_modify(|current| {
                if row.observed_at_ms < current.observed_at_ms {
                    *current = row;
                }
            })
            .or_insert(row);
    }
    let mut days = HashSet::new();
    let mut session_counts = BTreeMap::new();
    let mut volatility_counts = BTreeMap::new();
    let mut data_quality_counts = BTreeMap::new();
    for row in earliest.values() {
        days.insert(row.observed_at_ms.div_euclid(86_400_000));
        *session_counts.entry(row.session.clone()).or_default() += 1;
        *volatility_counts
            .entry(row.volatility_bucket.clone())
            .or_default() += 1;
        *data_quality_counts
            .entry(data_quality_bucket(row.data_quality).to_owned())
            .or_default() += 1;
    }
    let mut direction_counts = BTreeMap::new();
    for (_, settlement) in scored {
        let direction = if settlement.actual_up == Some(true) {
            "up"
        } else {
            "down"
        };
        *direction_counts.entry(direction.to_owned()).or_default() += 1;
    }
    DualShadowCoverageV1 {
        distinct_utc_days: days.len(),
        session_counts,
        volatility_counts,
        direction_counts,
        data_quality_counts,
    }
}

#[allow(clippy::too_many_arguments)]
fn health_gate(
    min_span_ms: i64,
    min_first_ready: usize,
    min_pairs: usize,
    min_sessions: usize,
    min_volatility: usize,
    counts: &DualShadowHealthCountsV1,
    coverage: &DualShadowCoverageV1,
    timeliness: &DualShadowTimelinessV1,
    collection_span_ms: i64,
    require_probability_edge: bool,
    v5: &DualShadowModelHealthV1,
    v6: &DualShadowModelHealthV1,
    paired: &DualShadowPairedHealthV1,
) -> DualShadowGateV1 {
    let mut blockers = Vec::new();
    if collection_span_ms < min_span_ms {
        blockers.push(format!(
            "collection span {}ms is below {}ms",
            collection_span_ms, min_span_ms
        ));
    }
    if counts.independent_scored_first_ready_events < min_first_ready {
        blockers.push(format!(
            "independent first-ready events {}/{}",
            counts.independent_scored_first_ready_events, min_first_ready
        ));
    }
    for (model, health) in [("v5", v5), ("v6", v6)] {
        let sample_count = health
            .selected
            .as_ref()
            .map_or(0, |metrics| metrics.sample_count);
        if sample_count < min_first_ready {
            blockers.push(format!(
                "{model} timely decisive first-ready samples {sample_count}/{min_first_ready}"
            ));
        }
    }
    if counts.exact_paired_comparisons < min_pairs {
        blockers.push(format!(
            "exact paired comparisons {}/{}",
            counts.exact_paired_comparisons, min_pairs
        ));
    }
    if counts.duplicate_rows > 0 {
        blockers.push(format!("duplicate rows {}", counts.duplicate_rows));
    }
    if counts.late_settlements > 0 {
        blockers.push(format!("late settlements {}", counts.late_settlements));
    }
    if counts.flat_settlements > 0 {
        blockers.push(format!("flat settlements {}", counts.flat_settlements));
    }
    if counts.missing_settlements > 0 {
        blockers.push(format!(
            "missing settlements {}",
            counts.missing_settlements
        ));
    }
    if counts.timestamp_mismatches > 0 {
        blockers.push(format!(
            "timestamp mismatches {}",
            counts.timestamp_mismatches
        ));
    }
    if coverage.session_counts.len() < min_sessions {
        blockers.push(format!(
            "session coverage {}/{}",
            coverage.session_counts.len(),
            min_sessions
        ));
    }
    if coverage.volatility_counts.len() < min_volatility {
        blockers.push(format!(
            "volatility coverage {}/{}",
            coverage.volatility_counts.len(),
            min_volatility
        ));
    }
    if coverage.direction_counts.len() < 2 {
        blockers.push(format!(
            "direction coverage {}/2",
            coverage.direction_counts.len()
        ));
    }
    if timeliness.settlement_timeliness_ratio.unwrap_or(0.0) < 0.98 {
        blockers.push("settlement timeliness is below 98%".to_owned());
    }
    if require_probability_edge {
        match (&paired.selected_v5, &paired.selected_v6) {
            (Some(v5_metrics), Some(v6_metrics))
                if v6_metrics.brier + 0.001 <= v5_metrics.brier
                    && v6_metrics.log_loss + 0.001 <= v5_metrics.log_loss
                    && v6_metrics.brier < 0.25 => {}
            _ => blockers.push(
                "v6 has no material paired OOS Brier/log-loss improvement over v5 and baseline"
                    .to_owned(),
            ),
        }
        if v6.expected_calibration_error.unwrap_or(f64::INFINITY) > 0.05 {
            blockers.push("v6 ECE exceeds 0.05 or is unavailable".to_owned());
        }
        if v6
            .confidence_errors
            .iter()
            .find(|item| (item.threshold - 0.75).abs() < 1e-9)
            .and_then(|item| item.wrong_rate)
            .unwrap_or(1.0)
            > 0.15
        {
            blockers.push("v6 high-confidence wrong rate exceeds 15% or is unavailable".to_owned());
        }
        if v5.selected.is_none() || v6.selected.is_none() {
            blockers.push("first-ready probability metrics are incomplete".to_owned());
        }
    }
    DualShadowGateV1 {
        ready: blockers.is_empty(),
        blockers,
    }
}

fn metrics(rows: &[Prediction]) -> Option<ProbabilityMetricsReportV1> {
    (!rows.is_empty()).then(|| {
        let brier = rows
            .iter()
            .map(|row| {
                let outcome = if row.event_up { 1.0 } else { 0.0 };
                (row.probability - outcome).powi(2)
            })
            .sum::<f64>()
            / rows.len() as f64;
        let log_loss = rows
            .iter()
            .map(|row| {
                let p = row.probability.clamp(1e-12, 1.0 - 1e-12);
                if row.event_up {
                    -p.ln()
                } else {
                    -(1.0 - p).ln()
                }
            })
            .sum::<f64>()
            / rows.len() as f64;
        ProbabilityMetricsReportV1 {
            sample_count: rows.len(),
            brier,
            log_loss,
        }
    })
}

fn reliability_bins(rows: &[Prediction]) -> Vec<ReliabilityBinV1> {
    (0..10)
        .filter_map(|index| {
            let lower = index as f64 / 10.0;
            let upper = (index + 1) as f64 / 10.0;
            let members = rows
                .iter()
                .filter(|row| row.probability >= lower && (index == 9 || row.probability < upper))
                .collect::<Vec<_>>();
            if members.is_empty() {
                return None;
            }
            let mean_probability =
                members.iter().map(|row| row.probability).sum::<f64>() / members.len() as f64;
            let observed_up_rate =
                members.iter().filter(|row| row.event_up).count() as f64 / members.len() as f64;
            Some(ReliabilityBinV1 {
                lower_bound: lower,
                upper_bound: upper,
                sample_count: members.len(),
                mean_probability,
                observed_up_rate,
                absolute_gap: (mean_probability - observed_up_rate).abs(),
            })
        })
        .collect()
}

fn ece(bins: &[ReliabilityBinV1], total: usize) -> Option<f64> {
    (total > 0).then(|| {
        bins.iter()
            .map(|bin| bin.absolute_gap * bin.sample_count as f64 / total as f64)
            .sum()
    })
}

fn confidence_error(rows: &[Prediction], threshold: f64) -> ConfidenceErrorV1 {
    let eligible = rows
        .iter()
        .filter(|row| row.probability.max(1.0 - row.probability) >= threshold)
        .collect::<Vec<_>>();
    let wrong_predictions = eligible
        .iter()
        .filter(|row| (row.probability >= 0.5) != row.event_up)
        .count();
    ConfidenceErrorV1 {
        threshold,
        predictions_at_or_above_threshold: eligible.len(),
        wrong_predictions,
        wrong_rate: (!eligible.is_empty())
            .then(|| wrong_predictions as f64 / eligible.len() as f64),
    }
}

fn distribution(mut values: Vec<f64>) -> DistributionSummaryV1 {
    values.retain(|value| value.is_finite());
    values.sort_by(f64::total_cmp);
    DistributionSummaryV1 {
        sample_count: values.len(),
        min: values.first().copied(),
        p50: percentile(&values, 0.50),
        p95: percentile(&values, 0.95),
        max: values.last().copied(),
    }
}

fn percentile(values: &[f64], quantile: f64) -> Option<f64> {
    if values.is_empty() {
        return None;
    }
    let index = ((values.len() - 1) as f64 * quantile).round() as usize;
    values.get(index).copied()
}

fn data_quality_bucket(value: f64) -> &'static str {
    if value >= 0.90 {
        "high"
    } else if value >= 0.75 {
        "medium"
    } else {
        "low"
    }
}

fn load_evaluations(path: &Path) -> anyhow::Result<(BTreeMap<String, EvaluationRow>, usize)> {
    load_unique(path, "evaluation_id", |row| {
        Ok(EvaluationRow {
            opportunity_id: row.required("opportunity_id")?.to_owned(),
            model: row.required("model")?.to_owned(),
            observed_at_ms: row.parse("observed_at_ms")?,
            readiness: row.required("readiness")?.to_owned(),
            raw_p_up: row.optional_parse("raw_p_up")?,
            calibrated_p_up: row.optional_parse("calibrated_p_up")?,
            evaluation_latency_ms: row.parse("evaluation_latency_ms")?,
            session: row.required("session")?.to_owned(),
            volatility_bucket: row.required("volatility_bucket")?.to_owned(),
            data_quality: row.parse("data_quality")?,
        })
    })
}

fn load_freezes(path: &Path) -> anyhow::Result<(BTreeMap<String, FreezeRow>, usize)> {
    load_unique(path, "freeze_id", |row| {
        Ok(FreezeRow {
            settlement_id: row.required("settlement_id")?.to_owned(),
            opportunity_id: row.required("opportunity_id")?.to_owned(),
            model: row.required("model")?.to_owned(),
            signal_ts_ms: row.parse("signal_ts_ms")?,
            target_ts_ms: row.parse("target_ts_ms")?,
            p_up: row.parse("p_up")?,
        })
    })
}

fn load_comparisons(path: &Path) -> anyhow::Result<(BTreeMap<String, ComparisonRow>, usize)> {
    load_unique(path, "comparison_id", |row| {
        Ok(ComparisonRow {
            settlement_id: row.required("settlement_id")?.to_owned(),
            opportunity_id: row.required("opportunity_id")?.to_owned(),
            signal_ts_ms: row.parse("signal_ts_ms")?,
            target_ts_ms: row.parse("target_ts_ms")?,
            v5_p_up: row.parse("v5_p_up")?,
            v6_p_up: row.parse("v6_p_up")?,
        })
    })
}

fn load_settlements(path: &Path) -> anyhow::Result<(BTreeMap<String, SettlementRow>, usize)> {
    load_unique(path, "settlement_id", |row| {
        Ok(SettlementRow {
            opportunity_id: row.required("opportunity_id")?.to_owned(),
            freeze_kind: row.required("freeze_kind")?.to_owned(),
            signal_ts_ms: row.parse("signal_ts_ms")?,
            target_ts_ms: row.parse("target_ts_ms")?,
            timely: row.parse("timely")?,
            actual_up: row.optional_parse("actual_up")?,
            v5_p_up: row.optional_parse("v5_p_up")?,
            v6_p_up: row.optional_parse("v6_p_up")?,
        })
    })
}

struct CsvRow<'a> {
    indexes: &'a HashMap<String, usize>,
    fields: &'a [String],
}

impl CsvRow<'_> {
    fn required(&self, name: &str) -> anyhow::Result<&str> {
        let value = self
            .indexes
            .get(name)
            .and_then(|index| self.fields.get(*index))
            .map(|value| value.trim())
            .unwrap_or_default();
        ensure!(!value.is_empty(), "CSV field {name} is empty");
        Ok(value)
    }

    fn parse<T>(&self, name: &str) -> anyhow::Result<T>
    where
        T: std::str::FromStr,
        T::Err: std::fmt::Display,
    {
        self.required(name)?
            .parse()
            .map_err(|error| anyhow::anyhow!("invalid CSV field {name}: {error}"))
    }

    fn optional_parse<T>(&self, name: &str) -> anyhow::Result<Option<T>>
    where
        T: std::str::FromStr,
        T::Err: std::fmt::Display,
    {
        let value = self
            .indexes
            .get(name)
            .and_then(|index| self.fields.get(*index))
            .map(|value| value.trim())
            .unwrap_or_default();
        if value.is_empty() {
            return Ok(None);
        }
        value
            .parse()
            .map(Some)
            .map_err(|error| anyhow::anyhow!("invalid CSV field {name}: {error}"))
    }
}

fn load_unique<T>(
    path: &Path,
    id_column: &str,
    mut parse: impl FnMut(&CsvRow<'_>) -> anyhow::Result<T>,
) -> anyhow::Result<(BTreeMap<String, T>, usize)> {
    let file = File::open(path).with_context(|| format!("open CSV {}", path.display()))?;
    let mut lines = BufReader::new(file).lines();
    let header = lines.next().transpose()?.context("CSV has no header")?;
    let indexes = split_csv_line(&header)
        .into_iter()
        .enumerate()
        .map(|(index, name)| (name, index))
        .collect::<HashMap<_, _>>();
    let id_index = *indexes
        .get(id_column)
        .with_context(|| format!("CSV is missing {id_column}"))?;
    let mut rows = BTreeMap::new();
    let mut duplicates = 0;
    for (line_index, line) in lines.enumerate() {
        let line = line?;
        if line.trim().is_empty() {
            continue;
        }
        let fields = split_csv_line(&line);
        let id = fields
            .get(id_index)
            .map(|value| value.trim())
            .unwrap_or_default();
        ensure!(
            !id.is_empty(),
            "CSV {} row {} has no {}",
            path.display(),
            line_index + 2,
            id_column
        );
        if rows.contains_key(id) {
            duplicates += 1;
            continue;
        }
        let parsed = parse(&CsvRow {
            indexes: &indexes,
            fields: &fields,
        })
        .with_context(|| format!("parse CSV {} row {}", path.display(), line_index + 2))?;
        rows.insert(id.to_owned(), parsed);
    }
    Ok((rows, duplicates))
}

fn split_csv_line(line: &str) -> Vec<String> {
    let mut fields = Vec::new();
    let mut field = String::new();
    let mut quoted = false;
    let mut chars = line.chars().peekable();
    while let Some(character) = chars.next() {
        match character {
            '"' if quoted && chars.peek() == Some(&'"') => {
                field.push('"');
                chars.next();
            }
            '"' => quoted = !quoted,
            ',' if !quoted => {
                fields.push(field);
                field = String::new();
            }
            _ => field.push(character),
        }
    }
    fields.push(field);
    fields
}

fn git_commit() -> anyhow::Result<String> {
    let output = Command::new("git")
        .args(["rev-parse", "HEAD"])
        .output()
        .context("run git rev-parse for dual-shadow report")?;
    ensure!(output.status.success(), "git rev-parse failed");
    let commit = String::from_utf8(output.stdout)?.trim().to_owned();
    ensure!(!commit.is_empty(), "dual-shadow report git commit is empty");
    Ok(commit)
}
