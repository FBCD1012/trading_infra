use std::{
    collections::{BTreeMap, HashMap, HashSet},
    fs::File,
    io::{BufRead, BufReader},
    path::Path,
    process::{Command, Stdio},
};

use anyhow::Context;
use chrono::{DateTime, Utc};
use serde::Serialize;

use crate::event_contract::{
    EventContractPayoff, EventOutcome, SETTLEMENT_HORIZON_SECS, STANDARD_WIN_R,
};
use crate::research::microstructure_freeze::{
    CandidateSignature, FreezeBlockEvidence, FreezeWindowMetric,
};

#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct EdgeBaselineConfig {
    pub min_samples: usize,
    pub cluster_gap_sec: u64,
    pub high_confidence_only: bool,
    pub execution_grade_only: bool,
    pub max_markout_lag_ms: i64,
}

impl Default for EdgeBaselineConfig {
    fn default() -> Self {
        Self {
            min_samples: 50,
            cluster_gap_sec: 15,
            high_confidence_only: true,
            execution_grade_only: true,
            max_markout_lag_ms: 5_000,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct MicrostructureMarkoutRecord {
    pub schema: MarkoutSchema,
    pub schema_version: String,
    pub feature_version: String,
    pub run_id: String,
    pub observation_id: String,
    pub event_cluster_id: String,
    pub sample_id: String,
    pub sample_time: String,
    pub target_markout_time: String,
    pub actual_markout_time: String,
    pub markout_lag_ms: Option<i64>,
    pub horizon_sec: u64,
    pub raw_markout_bps: f64,
    pub sample_type: String,
    pub flow_state: String,
    pub cvd_trend: String,
    pub depth_pressure: String,
    pub research_action: String,
    pub research_direction: String,
    pub research_reason: String,
    pub data_confidence: String,
    pub execution_grade: bool,
    pub vp_10m_poc: Option<f64>,
    pub vp_10m_position: String,
    pub vp_10m_delta: Option<f64>,
    pub market_session: String,
    pub volatility_60s_bps: Option<f64>,
    pub sample_latency_ms: Option<i64>,
    pub sample_orderbook_age_ms: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct WindowCoverageManifest {
    pub window_start_ms: i64,
    pub window_end_ms: i64,
    pub earliest_source_sample_ms: Option<i64>,
    pub latest_source_sample_ms: Option<i64>,
    pub source_files: Vec<String>,
    pub retained_rows: usize,
    pub settlement_rows: usize,
    pub distinct_10m_blocks: usize,
    pub covers_start: bool,
    pub covers_end: bool,
    pub complete: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct WindowedMarkoutLoad {
    pub records: Vec<MicrostructureMarkoutRecord>,
    pub coverage: WindowCoverageManifest,
}

impl WindowedMarkoutLoad {
    pub fn ensure_complete(&self) -> anyhow::Result<()> {
        anyhow::ensure!(
            self.coverage.complete,
            "incomplete markout window: start={} end={} covers_start={} covers_end={} settlement_rows={} sources={}",
            self.coverage.window_start_ms,
            self.coverage.window_end_ms,
            self.coverage.covers_start,
            self.coverage.covers_end,
            self.coverage.settlement_rows,
            self.coverage.source_files.len()
        );
        Ok(())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum MarkoutSchema {
    Legacy,
    V2,
    V3,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
pub enum TradeSide {
    FollowCvd,
    ReverseCvd,
}

#[derive(Debug, Clone, Serialize)]
pub struct EdgeBaselineReport {
    pub report_kind: &'static str,
    pub signal_time_field: &'static str,
    pub config: EdgeBaselineConfig,
    pub input_rows: usize,
    pub evaluated_rows: usize,
    pub clustered_rows: usize,
    pub legacy_rows: usize,
    pub v2_rows: usize,
    pub v3_rows: usize,
    pub excluded_incomplete_context_rows: usize,
    pub excluded_late_markout_rows: usize,
    pub groups: Vec<EdgeBaselineGroup>,
}

#[derive(Debug, Clone, Serialize)]
pub struct WindowedEdgeBaselineReport {
    pub window_start: String,
    pub window_end: String,
    pub report: EdgeBaselineReport,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ForwardWindowSpec {
    pub schedule_seed: u64,
    pub slot_start_ms: i64,
    pub random_offset_minutes: u64,
    pub window_start_ms: i64,
    pub window_end_ms: i64,
    pub settlement_delay_sec: u64,
    pub finalized_at_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ForwardWindowSchedule {
    pub schedule_seed: u64,
    pub slot_start: String,
    pub random_offset_minutes: u64,
    pub window_start: String,
    pub window_end: String,
    pub settlement_delay_sec: u64,
    pub finalized_at: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct ForwardWindowEdgeReport {
    pub report_kind: &'static str,
    pub signal_time_field: &'static str,
    pub schedule: ForwardWindowSchedule,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub coverage: Option<WindowCoverageManifest>,
    pub report: EdgeBaselineReport,
}

#[derive(Debug, Clone, Serialize)]
pub struct OutOfSampleEdgeReport {
    pub train_fraction: f64,
    pub selected_train_groups: usize,
    pub train: EdgeBaselineReport,
    pub evaluation: EdgeBaselineReport,
}

#[derive(Debug, Clone, Serialize)]
pub struct EdgeBaselineGroup {
    pub flow_state: String,
    pub cvd_trend: String,
    pub depth_pressure: String,
    pub trade_side: TradeSide,
    pub actual_side: String,
    pub vp_10m_position: String,
    pub market_session: String,
    pub volatility_bucket: String,
    pub latency_bucket: String,
    pub raw_samples: usize,
    pub samples: usize,
    pub wins: usize,
    pub win_rate: f64,
    pub condition_ev_r: f64,
    pub baseline_ev_r: f64,
    pub edge_vs_baseline_r: f64,
    pub condition_mean_bps: f64,
    pub baseline_mean_bps: f64,
    pub baseline_weighted_samples: usize,
    pub distinct_10m_blocks: usize,
    pub two_hour_windows: usize,
    pub positive_edge_windows: usize,
    pub positive_edge_window_ratio: f64,
    pub edge_ci_lower_r: f64,
    pub edge_ci_upper_r: f64,
    pub stable_candidate: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
enum DirectionalSide {
    Up,
    Down,
}

#[derive(Debug, Clone, Default)]
struct Stats {
    samples: usize,
    wins: usize,
    payout_sum: f64,
    signed_bps_sum: f64,
}

#[derive(Debug, Clone, Default)]
struct GroupAccumulator {
    stats: Stats,
    baseline_ev_sum: f64,
    baseline_bps_sum: f64,
    baseline_weighted_samples: usize,
    edge_points: Vec<(i64, f64)>,
}

#[derive(Debug, Clone, Default)]
struct FreezeMetricAccumulator {
    stats: Stats,
    baseline_ev_sum: f64,
    condition_points: Vec<(i64, f64)>,
    edge_points: Vec<(i64, f64)>,
}

const BLOCK_BOOTSTRAP_MS: i64 = 600_000;
const STABILITY_WINDOW_MS: i64 = 7_200_000;
const BOOTSTRAP_ITERATIONS: usize = 1_000;

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct GroupKey {
    flow_state: String,
    cvd_trend: String,
    depth_pressure: String,
    trade_side: TradeSide,
    actual_side: DirectionalSide,
    vp_10m_position: String,
    market_session: String,
    volatility_bucket: String,
    latency_bucket: String,
}

impl Stats {
    fn record(&mut self, raw_markout_bps: f64, side: DirectionalSide) {
        let signed_bps = side.signed_bps(raw_markout_bps);
        let win = signed_bps > 0.0;
        let payoff = EventContractPayoff::standard();
        self.samples += 1;
        self.wins += usize::from(win);
        self.payout_sum += payoff.realized_r(if win {
            EventOutcome::Win
        } else {
            EventOutcome::Loss
        });
        self.signed_bps_sum += signed_bps;
    }

    fn ev(&self) -> f64 {
        if self.samples == 0 {
            return 0.0;
        }
        self.payout_sum / self.samples as f64
    }

    fn mean_bps(&self) -> f64 {
        if self.samples == 0 {
            return 0.0;
        }
        self.signed_bps_sum / self.samples as f64
    }
}

impl DirectionalSide {
    fn signed_bps(self, raw_markout_bps: f64) -> f64 {
        match self {
            DirectionalSide::Up => raw_markout_bps,
            DirectionalSide::Down => -raw_markout_bps,
        }
    }

    fn label(self) -> &'static str {
        match self {
            DirectionalSide::Up => "Up",
            DirectionalSide::Down => "Down",
        }
    }
}

pub fn build_edge_baseline_report(
    records: &[MicrostructureMarkoutRecord],
    config: EdgeBaselineConfig,
) -> EdgeBaselineReport {
    let legacy_rows = records
        .iter()
        .filter(|record| record.schema == MarkoutSchema::Legacy)
        .count();
    let v2_rows = records
        .iter()
        .filter(|record| record.schema == MarkoutSchema::V2)
        .count();
    let v3_rows = records
        .iter()
        .filter(|record| record.schema == MarkoutSchema::V3)
        .count();
    let excluded_incomplete_context_rows = records
        .iter()
        .filter(|record| record.schema == MarkoutSchema::Legacy || !has_complete_context(record))
        .count();
    let excluded_late_markout_rows = records
        .iter()
        .filter(|record| record.horizon_sec == SETTLEMENT_HORIZON_SECS)
        .filter(|record| is_modern_schema(record) && !markout_is_timely(record, config))
        .count();
    let mut eligible = records
        .iter()
        .filter(|record| record_eligible(record, config))
        .filter(|record| is_modern_schema(record) && has_complete_context(record))
        .filter_map(|record| {
            parse_sample_time_ms(&record.sample_time)
                .map(|ts_ms| (ts_ms, hour_bucket_ms(ts_ms), record))
        })
        .collect::<Vec<_>>();
    eligible.sort_by_key(|(ts_ms, _, _)| *ts_ms);
    let evaluated_rows = eligible.len();

    let mut raw_counts = BTreeMap::<GroupKey, usize>::new();
    for (_, _, record) in &eligible {
        for trade_side in [TradeSide::FollowCvd, TradeSide::ReverseCvd] {
            let Some(actual_side) = actual_side(record.cvd_trend.as_str(), trade_side) else {
                continue;
            };
            *raw_counts
                .entry(GroupKey::from_record(record, trade_side, actual_side))
                .or_default() += 1;
        }
    }

    let clustered =
        cluster_eligible_records(&eligible, (config.cluster_gap_sec.max(1) as i64) * 1_000);

    let mut hourly_baseline = BTreeMap::<(String, String, String, DirectionalSide), Stats>::new();
    for (_, hour, record) in &clustered {
        let market_session = normalized_context(&record.market_session);
        let volatility_bucket = volatility_bucket(record.volatility_60s_bps).to_string();
        for side in [DirectionalSide::Up, DirectionalSide::Down] {
            hourly_baseline
                .entry((
                    hour.clone(),
                    market_session.clone(),
                    volatility_bucket.clone(),
                    side,
                ))
                .or_default()
                .record(record.raw_markout_bps, side);
        }
    }

    let mut groups = BTreeMap::<GroupKey, GroupAccumulator>::new();
    for (ts_ms, hour, record) in &clustered {
        for trade_side in [TradeSide::FollowCvd, TradeSide::ReverseCvd] {
            let Some(actual_side) = actual_side(record.cvd_trend.as_str(), trade_side) else {
                continue;
            };
            let market_session = normalized_context(&record.market_session);
            let volatility_bucket = volatility_bucket(record.volatility_60s_bps).to_string();
            let Some(baseline) = hourly_baseline.get(&(
                hour.clone(),
                market_session.clone(),
                volatility_bucket.clone(),
                actual_side,
            )) else {
                continue;
            };
            let key = GroupKey::from_record(record, trade_side, actual_side);
            let group = groups.entry(key).or_default();
            group.stats.record(record.raw_markout_bps, actual_side);
            group.baseline_ev_sum += baseline.ev();
            group.baseline_bps_sum += baseline.mean_bps();
            group.baseline_weighted_samples += baseline.samples;
            let condition_result_r = EventContractPayoff::standard().realized_r(
                if actual_side.signed_bps(record.raw_markout_bps) > 0.0 {
                    EventOutcome::Win
                } else {
                    EventOutcome::Loss
                },
            );
            group
                .edge_points
                .push((*ts_ms, condition_result_r - baseline.ev()));
        }
    }

    let mut groups = groups
        .into_iter()
        .filter(|(_, accumulator)| accumulator.stats.samples >= config.min_samples)
        .map(|(key, accumulator)| {
            let samples = accumulator.stats.samples;
            let baseline_ev_r = accumulator.baseline_ev_sum / samples as f64;
            let baseline_mean_bps = accumulator.baseline_bps_sum / samples as f64;
            let condition_ev_r = accumulator.stats.ev();
            let (edge_ci_lower_r, edge_ci_upper_r) = block_bootstrap_ci(&accumulator.edge_points);
            let distinct_10m_blocks = accumulator
                .edge_points
                .iter()
                .map(|(ts_ms, _)| ts_ms / BLOCK_BOOTSTRAP_MS)
                .collect::<std::collections::BTreeSet<_>>()
                .len();
            let window_edges = stability_window_edges(&accumulator.edge_points);
            let two_hour_windows = window_edges.len();
            let positive_edge_windows = window_edges.iter().filter(|edge| **edge > 0.0).count();
            let positive_edge_window_ratio = if two_hour_windows == 0 {
                0.0
            } else {
                positive_edge_windows as f64 / two_hour_windows as f64
            };
            let edge_vs_baseline_r = condition_ev_r - baseline_ev_r;
            let raw_samples = raw_counts.get(&key).copied().unwrap_or(samples);
            let stable_candidate = key.flow_state != "Unavailable"
                && condition_ev_r > 0.0
                && edge_vs_baseline_r > 0.0
                && edge_ci_lower_r > 0.0
                && two_hour_windows >= 3
                && positive_edge_window_ratio >= 2.0 / 3.0;
            EdgeBaselineGroup {
                flow_state: key.flow_state,
                cvd_trend: key.cvd_trend,
                depth_pressure: key.depth_pressure,
                trade_side: key.trade_side,
                actual_side: key.actual_side.label().to_string(),
                vp_10m_position: key.vp_10m_position.clone(),
                market_session: key.market_session.clone(),
                volatility_bucket: key.volatility_bucket.clone(),
                latency_bucket: key.latency_bucket.clone(),
                raw_samples,
                samples,
                wins: accumulator.stats.wins,
                win_rate: accumulator.stats.wins as f64 / samples as f64,
                condition_ev_r,
                baseline_ev_r,
                edge_vs_baseline_r,
                condition_mean_bps: accumulator.stats.mean_bps(),
                baseline_mean_bps,
                baseline_weighted_samples: accumulator.baseline_weighted_samples,
                distinct_10m_blocks,
                two_hour_windows,
                positive_edge_windows,
                positive_edge_window_ratio,
                edge_ci_lower_r,
                edge_ci_upper_r,
                stable_candidate,
            }
        })
        .collect::<Vec<_>>();
    groups.sort_by(|a, b| {
        b.stable_candidate.cmp(&a.stable_candidate).then_with(|| {
            b.edge_vs_baseline_r
                .total_cmp(&a.edge_vs_baseline_r)
                .then_with(|| b.samples.cmp(&a.samples))
        })
    });

    EdgeBaselineReport {
        report_kind: "realized_edge_report",
        signal_time_field: "sample_time",
        config,
        input_rows: records.len(),
        evaluated_rows,
        clustered_rows: clustered.len(),
        legacy_rows,
        v2_rows,
        v3_rows,
        excluded_incomplete_context_rows,
        excluded_late_markout_rows,
        groups,
    }
}

impl GroupKey {
    fn from_record(
        record: &MicrostructureMarkoutRecord,
        trade_side: TradeSide,
        actual_side: DirectionalSide,
    ) -> Self {
        Self {
            flow_state: record.flow_state.clone(),
            cvd_trend: record.cvd_trend.clone(),
            depth_pressure: record.depth_pressure.clone(),
            trade_side,
            actual_side,
            vp_10m_position: normalized_context(&record.vp_10m_position),
            market_session: normalized_context(&record.market_session),
            volatility_bucket: volatility_bucket(record.volatility_60s_bps).to_string(),
            latency_bucket: latency_bucket(record.sample_latency_ms).to_string(),
        }
    }
}

fn cluster_eligible_records<'a>(
    eligible: &[(i64, String, &'a MicrostructureMarkoutRecord)],
    cluster_gap_ms: i64,
) -> Vec<(i64, String, &'a MicrostructureMarkoutRecord)> {
    let mut clustered = Vec::new();
    let mut previous: Option<(i64, &MicrostructureMarkoutRecord)> = None;
    for (ts_ms, hour, record) in eligible {
        let same_episode = previous.is_some_and(|(previous_ts, previous_record)| {
            *ts_ms - previous_ts <= cluster_gap_ms
                && cluster_context_key(previous_record) == cluster_context_key(record)
        });
        if !same_episode {
            clustered.push((*ts_ms, hour.clone(), *record));
        }
        previous = Some((*ts_ms, *record));
    }
    clustered
}

fn cluster_context_key(record: &MicrostructureMarkoutRecord) -> String {
    format!(
        "{}|{}|{}|{}|{}|{}",
        record.flow_state,
        record.cvd_trend,
        record.depth_pressure,
        normalized_context(&record.vp_10m_position),
        normalized_context(&record.market_session),
        volatility_bucket(record.volatility_60s_bps),
    )
}

fn stability_window_edges(points: &[(i64, f64)]) -> Vec<f64> {
    let mut windows = BTreeMap::<i64, Vec<f64>>::new();
    for (ts_ms, edge) in points {
        windows
            .entry(ts_ms / STABILITY_WINDOW_MS)
            .or_default()
            .push(*edge);
    }
    windows
        .into_values()
        .map(|values| values.iter().sum::<f64>() / values.len() as f64)
        .collect()
}

fn block_bootstrap_ci(points: &[(i64, f64)]) -> (f64, f64) {
    let mut blocks = BTreeMap::<i64, Vec<f64>>::new();
    for (ts_ms, edge) in points {
        blocks
            .entry(ts_ms / BLOCK_BOOTSTRAP_MS)
            .or_default()
            .push(*edge);
    }
    let block_means = blocks
        .into_values()
        .map(|values| values.iter().sum::<f64>() / values.len() as f64)
        .collect::<Vec<_>>();
    if block_means.is_empty() {
        return (0.0, 0.0);
    }
    if block_means.len() == 1 {
        return (block_means[0], block_means[0]);
    }

    let mut state = 0x9E37_79B9_7F4A_7C15_u64 ^ block_means.len() as u64;
    let mut estimates = Vec::with_capacity(BOOTSTRAP_ITERATIONS);
    for _ in 0..BOOTSTRAP_ITERATIONS {
        let mut sum = 0.0;
        for _ in 0..block_means.len() {
            state ^= state >> 12;
            state ^= state << 25;
            state ^= state >> 27;
            let random = state.wrapping_mul(2_685_821_657_736_338_717);
            let index = ((random >> 32) as usize) % block_means.len();
            sum += block_means[index];
        }
        estimates.push(sum / block_means.len() as f64);
    }
    estimates.sort_by(f64::total_cmp);
    let lower_index = ((BOOTSTRAP_ITERATIONS as f64) * 0.025).floor() as usize;
    let upper_index = (((BOOTSTRAP_ITERATIONS as f64) * 0.975).ceil() as usize)
        .saturating_sub(1)
        .min(estimates.len() - 1);
    (estimates[lower_index], estimates[upper_index])
}

pub fn filter_recent_records(
    records: &[MicrostructureMarkoutRecord],
    recent_hours: u64,
) -> Vec<MicrostructureMarkoutRecord> {
    let Some(latest_ts_ms) = records
        .iter()
        .filter_map(|record| parse_sample_time_ms(&record.sample_time))
        .max()
    else {
        return Vec::new();
    };
    let cutoff_ts_ms = latest_ts_ms - (recent_hours as i64) * 60 * 60 * 1_000;
    records
        .iter()
        .filter(|record| {
            parse_sample_time_ms(&record.sample_time).is_some_and(|ts_ms| ts_ms >= cutoff_ts_ms)
        })
        .cloned()
        .collect()
}

pub fn build_windowed_edge_baseline_reports(
    records: &[MicrostructureMarkoutRecord],
    config: EdgeBaselineConfig,
    window_hours: u64,
) -> Vec<WindowedEdgeBaselineReport> {
    let window_hours = window_hours.max(1);
    let window_ms = (window_hours as i64) * 60 * 60 * 1_000;
    let mut buckets = BTreeMap::<i64, Vec<MicrostructureMarkoutRecord>>::new();
    for record in records {
        let Some(ts_ms) = parse_sample_time_ms(&record.sample_time) else {
            continue;
        };
        let window_start_ms = (ts_ms / window_ms) * window_ms;
        buckets
            .entry(window_start_ms)
            .or_default()
            .push(record.clone());
    }

    buckets
        .into_iter()
        .map(|(window_start_ms, rows)| WindowedEdgeBaselineReport {
            window_start: format_time_ms(window_start_ms),
            window_end: format_time_ms(window_start_ms + window_ms),
            report: build_edge_baseline_report(&rows, config),
        })
        .collect()
}

pub fn build_forward_window_edge_report(
    records: &[MicrostructureMarkoutRecord],
    config: EdgeBaselineConfig,
    spec: ForwardWindowSpec,
) -> anyhow::Result<ForwardWindowEdgeReport> {
    anyhow::ensure!(
        spec.window_end_ms > spec.window_start_ms,
        "forward window end must be after start"
    );
    anyhow::ensure!(
        spec.window_start_ms
            == spec.slot_start_ms + (spec.random_offset_minutes as i64) * 60 * 1_000,
        "forward window start must match slot start plus random offset"
    );
    anyhow::ensure!(
        spec.finalized_at_ms >= spec.window_end_ms + (spec.settlement_delay_sec as i64) * 1_000,
        "forward window finalized before settlement delay elapsed"
    );

    let rows = records
        .iter()
        .filter(|record| {
            parse_sample_time_ms(&record.sample_time)
                .is_some_and(|ts_ms| ts_ms >= spec.window_start_ms && ts_ms < spec.window_end_ms)
        })
        .cloned()
        .collect::<Vec<_>>();

    Ok(ForwardWindowEdgeReport {
        report_kind: "realized_edge_report",
        signal_time_field: "sample_time",
        schedule: ForwardWindowSchedule {
            schedule_seed: spec.schedule_seed,
            slot_start: format_time_ms(spec.slot_start_ms),
            random_offset_minutes: spec.random_offset_minutes,
            window_start: format_time_ms(spec.window_start_ms),
            window_end: format_time_ms(spec.window_end_ms),
            settlement_delay_sec: spec.settlement_delay_sec,
            finalized_at: format_time_ms(spec.finalized_at_ms),
        },
        coverage: None,
        report: build_edge_baseline_report(&rows, config),
    })
}

pub fn build_freeze_window_metrics(
    records: &[MicrostructureMarkoutRecord],
    config: EdgeBaselineConfig,
    window_start_ms: i64,
    window_end_ms: i64,
) -> Vec<FreezeWindowMetric> {
    if window_end_ms <= window_start_ms {
        return Vec::new();
    }
    let mut eligible = records
        .iter()
        .filter(|record| record_eligible(record, config))
        .filter(|record| is_modern_schema(record) && has_complete_context(record))
        .filter_map(|record| {
            parse_sample_time_ms(&record.sample_time).and_then(|ts_ms| {
                (ts_ms >= window_start_ms && ts_ms < window_end_ms)
                    .then(|| (ts_ms, hour_bucket_ms(ts_ms), record))
            })
        })
        .collect::<Vec<_>>();
    eligible.sort_by_key(|(ts_ms, _, _)| *ts_ms);
    let clustered =
        cluster_eligible_records(&eligible, (config.cluster_gap_sec.max(1) as i64) * 1_000);

    let mut hourly_baseline = BTreeMap::<(String, String, String, DirectionalSide), Stats>::new();
    for (_, hour, record) in &clustered {
        let market_session = normalized_context(&record.market_session);
        let volatility_bucket = volatility_bucket(record.volatility_60s_bps).to_string();
        for side in [DirectionalSide::Up, DirectionalSide::Down] {
            hourly_baseline
                .entry((
                    hour.clone(),
                    market_session.clone(),
                    volatility_bucket.clone(),
                    side,
                ))
                .or_default()
                .record(record.raw_markout_bps, side);
        }
    }

    let mut accumulators = BTreeMap::<String, (CandidateSignature, FreezeMetricAccumulator)>::new();
    for (ts_ms, hour, record) in &clustered {
        for trade_side in [TradeSide::FollowCvd, TradeSide::ReverseCvd] {
            let Some(actual_side) = actual_side(record.cvd_trend.as_str(), trade_side) else {
                continue;
            };
            let market_session = normalized_context(&record.market_session);
            let volatility_bucket = volatility_bucket(record.volatility_60s_bps).to_string();
            let Some(baseline) = hourly_baseline.get(&(
                hour.clone(),
                market_session.clone(),
                volatility_bucket.clone(),
                actual_side,
            )) else {
                continue;
            };
            let signature = CandidateSignature {
                schema_version: record.schema_version.clone(),
                feature_version: record.feature_version.clone(),
                cluster_gap_sec: config.cluster_gap_sec,
                flow_state: record.flow_state.clone(),
                cvd_trend: record.cvd_trend.clone(),
                depth_pressure: record.depth_pressure.clone(),
                trade_side: match trade_side {
                    TradeSide::FollowCvd => "FollowCvd",
                    TradeSide::ReverseCvd => "ReverseCvd",
                }
                .to_string(),
                vp_10m_position: normalized_context(&record.vp_10m_position),
                market_session,
                volatility_bucket,
                horizon_sec: SETTLEMENT_HORIZON_SECS,
                payout_r: STANDARD_WIN_R,
            };
            let condition_hash = signature.condition_hash();
            let accumulator = &mut accumulators
                .entry(condition_hash)
                .or_insert_with(|| (signature, FreezeMetricAccumulator::default()))
                .1;
            accumulator
                .stats
                .record(record.raw_markout_bps, actual_side);
            accumulator.baseline_ev_sum += baseline.ev();
            let condition_result_r = EventContractPayoff::standard().realized_r(
                if actual_side.signed_bps(record.raw_markout_bps) > 0.0 {
                    EventOutcome::Win
                } else {
                    EventOutcome::Loss
                },
            );
            accumulator
                .condition_points
                .push((*ts_ms, condition_result_r));
            accumulator
                .edge_points
                .push((*ts_ms, condition_result_r - baseline.ev()));
        }
    }

    let mut metrics = accumulators
        .into_values()
        .filter(|(_, accumulator)| accumulator.stats.samples >= config.min_samples)
        .map(|(signature, accumulator)| {
            let samples = accumulator.stats.samples;
            let baseline_ev_r = accumulator.baseline_ev_sum / samples as f64;
            let condition_ev_r = accumulator.stats.ev();
            let condition_ev_ci_lower_r = block_bootstrap_ci(&accumulator.condition_points).0;
            let edge_ci_lower_r = block_bootstrap_ci(&accumulator.edge_points).0;
            let distinct_10m_blocks = accumulator
                .edge_points
                .iter()
                .map(|(ts_ms, _)| ts_ms / BLOCK_BOOTSTRAP_MS)
                .collect::<std::collections::BTreeSet<_>>()
                .len();
            let mut blocks = BTreeMap::<i64, FreezeBlockEvidence>::new();
            for ((ts_ms, condition_result_r), (_, edge_r)) in accumulator
                .condition_points
                .iter()
                .zip(&accumulator.edge_points)
            {
                let block_start_ms = (ts_ms / BLOCK_BOOTSTRAP_MS) * BLOCK_BOOTSTRAP_MS;
                let block = blocks
                    .entry(block_start_ms)
                    .or_insert_with(|| FreezeBlockEvidence {
                        block_start_ms,
                        samples: 0,
                        wins: 0,
                        condition_payoff_sum_r: 0.0,
                        edge_sum_r: 0.0,
                    });
                block.samples += 1;
                block.wins += usize::from(*condition_result_r > 0.0);
                block.condition_payoff_sum_r += condition_result_r;
                block.edge_sum_r += edge_r;
            }
            FreezeWindowMetric {
                signature,
                samples,
                wins: accumulator.stats.wins,
                distinct_10m_blocks,
                condition_ev_r,
                baseline_ev_r,
                edge_vs_baseline_r: condition_ev_r - baseline_ev_r,
                condition_ev_ci_lower_r,
                edge_ci_lower_r,
                blocks: blocks.into_values().collect(),
            }
        })
        .collect::<Vec<_>>();
    metrics.sort_by(|a, b| {
        b.edge_vs_baseline_r
            .total_cmp(&a.edge_vs_baseline_r)
            .then_with(|| b.samples.cmp(&a.samples))
    });
    metrics
}

pub fn build_out_of_sample_edge_report(
    records: &[MicrostructureMarkoutRecord],
    config: EdgeBaselineConfig,
    train_fraction: f64,
) -> anyhow::Result<OutOfSampleEdgeReport> {
    anyhow::ensure!(
        train_fraction > 0.0 && train_fraction < 1.0,
        "train fraction must be between 0 and 1"
    );
    let mut chronological = records
        .iter()
        .filter(|record| record_eligible(record, config) && has_complete_context(record))
        .filter_map(|record| parse_sample_time_ms(&record.sample_time).map(|ts| (ts, record)))
        .collect::<Vec<_>>();
    chronological.sort_by_key(|(ts, _)| *ts);
    let split = ((chronological.len() as f64) * train_fraction).floor() as usize;
    anyhow::ensure!(
        split > 0 && split < chronological.len(),
        "insufficient rows for split"
    );

    let train_records = chronological[..split]
        .iter()
        .map(|(_, record)| (*record).clone())
        .collect::<Vec<_>>();
    let evaluation_records = chronological[split..]
        .iter()
        .map(|(_, record)| (*record).clone())
        .collect::<Vec<_>>();
    let train = build_edge_baseline_report(&train_records, config);
    let selected_signatures = train
        .groups
        .iter()
        .map(group_signature)
        .collect::<std::collections::BTreeSet<_>>();
    let selected_train_groups = selected_signatures.len();
    let mut evaluation = build_edge_baseline_report(&evaluation_records, config);
    evaluation
        .groups
        .retain(|group| selected_signatures.contains(&group_signature(group)));

    Ok(OutOfSampleEdgeReport {
        train_fraction,
        selected_train_groups,
        train,
        evaluation,
    })
}

pub fn load_microstructure_markouts_csv(
    path: impl AsRef<Path>,
) -> anyhow::Result<Vec<MicrostructureMarkoutRecord>> {
    let path = path.as_ref();
    let file = File::open(path).with_context(|| format!("failed to open {}", path.display()))?;
    let mut records = Vec::new();
    visit_microstructure_markout_reader(BufReader::new(file), path, |record| {
        records.push(record);
        Ok(())
    })?;
    Ok(records)
}

pub fn load_microstructure_markout_window(
    active_path: impl AsRef<Path>,
    window_start_ms: i64,
    window_end_ms: i64,
) -> anyhow::Result<WindowedMarkoutLoad> {
    anyhow::ensure!(
        window_end_ms > window_start_ms,
        "markout window end must be after start"
    );
    let active_path = active_path.as_ref();
    let sources = discover_markout_sources(active_path)?;
    anyhow::ensure!(
        !sources.is_empty(),
        "no markout sources found for {}",
        active_path.display()
    );

    let mut records = Vec::new();
    let mut seen = HashSet::new();
    let mut earliest_source_sample_ms = None::<i64>;
    let mut latest_source_sample_ms = None::<i64>;
    for source in &sources {
        visit_microstructure_markout_source(source, |record| {
            let Some(sample_ms) = parse_sample_time_ms(&record.sample_time) else {
                return Ok(());
            };
            earliest_source_sample_ms =
                Some(earliest_source_sample_ms.map_or(sample_ms, |value| value.min(sample_ms)));
            latest_source_sample_ms =
                Some(latest_source_sample_ms.map_or(sample_ms, |value| value.max(sample_ms)));
            if sample_ms < window_start_ms || sample_ms >= window_end_ms {
                return Ok(());
            }
            let lineage = if record.observation_id.is_empty() {
                record.sample_id.as_str()
            } else {
                record.observation_id.as_str()
            };
            let dedup_key = format!("{lineage}|{}", record.horizon_sec);
            if seen.insert(dedup_key) {
                records.push(record);
            }
            Ok(())
        })?;
    }
    records.sort_by(|left, right| left.sample_time.cmp(&right.sample_time));

    const COVERAGE_END_TOLERANCE_MS: i64 = 60_000;
    let covers_start = earliest_source_sample_ms.is_some_and(|value| value <= window_start_ms);
    let covers_end = latest_source_sample_ms
        .is_some_and(|value| value >= window_end_ms.saturating_sub(COVERAGE_END_TOLERANCE_MS));
    let settlement_rows = records
        .iter()
        .filter(|record| record.horizon_sec == SETTLEMENT_HORIZON_SECS)
        .count();
    let distinct_10m_blocks = records
        .iter()
        .filter(|record| record.horizon_sec == SETTLEMENT_HORIZON_SECS)
        .filter_map(|record| parse_sample_time_ms(&record.sample_time))
        .map(|value| value / BLOCK_BOOTSTRAP_MS)
        .collect::<std::collections::BTreeSet<_>>()
        .len();
    let complete = covers_start && covers_end && settlement_rows > 0;
    let coverage = WindowCoverageManifest {
        window_start_ms,
        window_end_ms,
        earliest_source_sample_ms,
        latest_source_sample_ms,
        source_files: sources
            .iter()
            .map(|path| path.display().to_string())
            .collect(),
        retained_rows: records.len(),
        settlement_rows,
        distinct_10m_blocks,
        covers_start,
        covers_end,
        complete,
    };
    Ok(WindowedMarkoutLoad { records, coverage })
}

fn discover_markout_sources(active_path: &Path) -> anyhow::Result<Vec<std::path::PathBuf>> {
    let parent = active_path.parent().unwrap_or_else(|| Path::new("."));
    let active_name = active_path
        .file_name()
        .and_then(|value| value.to_str())
        .with_context(|| format!("invalid markout path {}", active_path.display()))?;
    let archive_prefix = format!("{active_name}.");
    let mut sources = std::fs::read_dir(parent)
        .with_context(|| format!("failed to scan markout directory {}", parent.display()))?
        .filter_map(Result::ok)
        .filter_map(|entry| {
            let path = entry.path();
            let name = path.file_name()?.to_str()?;
            if name == active_name {
                return Some((0_usize, path));
            }
            let suffix = name.strip_prefix(&archive_prefix)?;
            let numeric = suffix.strip_suffix(".gz").unwrap_or(suffix);
            let index = numeric.parse::<usize>().ok()?;
            Some((index, path))
        })
        .collect::<Vec<_>>();
    sources.sort_by(|left, right| right.0.cmp(&left.0));
    Ok(sources.into_iter().map(|(_, path)| path).collect())
}

fn visit_microstructure_markout_source(
    path: &Path,
    visit: impl FnMut(MicrostructureMarkoutRecord) -> anyhow::Result<()>,
) -> anyhow::Result<()> {
    if path.extension().is_some_and(|extension| extension == "gz") {
        let mut child = Command::new("gzip")
            .args(["-cd"])
            .arg(path)
            .stdout(Stdio::piped())
            .spawn()
            .with_context(|| format!("failed to open gzip archive {}", path.display()))?;
        let stdout = child
            .stdout
            .take()
            .with_context(|| format!("missing gzip output for {}", path.display()))?;
        visit_microstructure_markout_reader(BufReader::new(stdout), path, visit)?;
        let status = child
            .wait()
            .with_context(|| format!("failed to finish gzip archive {}", path.display()))?;
        anyhow::ensure!(status.success(), "gzip failed to read {}", path.display());
        return Ok(());
    }
    let file = File::open(path).with_context(|| format!("failed to open {}", path.display()))?;
    visit_microstructure_markout_reader(BufReader::new(file), path, visit)
}

fn visit_microstructure_markout_reader<R: BufRead>(
    reader: R,
    path: &Path,
    mut visit: impl FnMut(MicrostructureMarkoutRecord) -> anyhow::Result<()>,
) -> anyhow::Result<()> {
    let mut lines = reader.lines();
    let header = lines
        .next()
        .transpose()
        .with_context(|| format!("failed to read header {}", path.display()))?
        .ok_or_else(|| anyhow::anyhow!("empty csv {}", path.display()))?;
    let columns = split_csv_line(&header);
    let indexes = columns
        .iter()
        .enumerate()
        .map(|(index, column)| (column.as_str(), index))
        .collect::<HashMap<_, _>>();

    for required in [
        "sample_time",
        "horizon_sec",
        "raw_markout_bps",
        "sample_type",
        "flow_state",
        "cvd_trend",
        "depth_pressure",
        "data_confidence",
        "execution_grade",
    ] {
        if !indexes.contains_key(required) {
            anyhow::bail!("missing required column `{required}` in {}", path.display());
        }
    }

    let is_v3 = [
        "schema_version",
        "feature_version",
        "run_id",
        "observation_id",
        "event_cluster_id",
    ]
    .iter()
    .all(|name| indexes.contains_key(name));
    let schema = if is_v3 {
        MarkoutSchema::V3
    } else if [
        "sample_id",
        "target_markout_time",
        "actual_markout_time",
        "markout_lag_ms",
        "vp_10m_poc",
        "vp_10m_position",
        "vp_10m_delta",
        "market_session",
        "volatility_60s_bps",
        "sample_latency_ms",
        "sample_orderbook_age_ms",
    ]
    .iter()
    .all(|name| indexes.contains_key(name))
    {
        MarkoutSchema::V2
    } else {
        MarkoutSchema::Legacy
    };
    for (line_index, line) in lines.enumerate() {
        let line = line.with_context(|| format!("failed to read csv line {}", line_index + 2))?;
        if line.trim().is_empty() {
            continue;
        }
        let fields = split_csv_line(&line);
        let record = parse_markout_record(&fields, &indexes, schema).with_context(|| {
            format!("failed to parse {} line {}", path.display(), line_index + 2)
        })?;
        visit(record)?;
    }
    Ok(())
}

pub fn format_edge_baseline_report(report: &EdgeBaselineReport, top: usize) -> String {
    let mut output = String::new();
    output.push_str(&format!(
        "盘口条件 Edge 报表 | horizon={}s | payout={:.2}R | 输入={} | v3={} v2={} legacy={} 排除不完整上下文={} | 评估={} | 事件簇={} | min_samples={} | cluster_gap={}s\n",
        SETTLEMENT_HORIZON_SECS,
        STANDARD_WIN_R,
        report.input_rows,
        report.v3_rows,
        report.v2_rows,
        report.legacy_rows,
        report.excluded_incomplete_context_rows,
        report.evaluated_rows,
        report.clustered_rows,
        report.config.min_samples,
        report.config.cluster_gap_sec
    ));
    output.push_str("排序=按 edge_vs_baseline 从高到低；edge=条件EV-同小时市场基准EV\n");
    if report.groups.is_empty() {
        output.push_str("没有满足样本门槛的组合。\n");
        return output;
    }
    for group in report.groups.iter().take(top) {
        output.push_str(&format!(
            "{} | {} | {} | VP={} session={} vol={} latency={} | {:?}->{:<4} | raw={} 事件簇={} blocks={} | win={:.1}% | 条件EV={:+.3}R | 基准EV={:+.3}R | edge={:+.3}R | 95%CI=[{:+.3},{:+.3}] | 正窗={}/{}({:.1}%) | stable={} | bps={:+.2}/{:+.2}\n",
            group.flow_state,
            group.cvd_trend,
            group.depth_pressure,
            group.vp_10m_position,
            group.market_session,
            group.volatility_bucket,
            group.latency_bucket,
            group.trade_side,
            group.actual_side,
            group.raw_samples,
            group.samples,
            group.distinct_10m_blocks,
            group.win_rate * 100.0,
            group.condition_ev_r,
            group.baseline_ev_r,
            group.edge_vs_baseline_r,
            group.edge_ci_lower_r,
            group.edge_ci_upper_r,
            group.positive_edge_windows,
            group.two_hour_windows,
            group.positive_edge_window_ratio * 100.0,
            group.stable_candidate,
            group.condition_mean_bps,
            group.baseline_mean_bps
        ));
    }
    output
}

pub fn format_windowed_edge_baseline_reports(
    reports: &[WindowedEdgeBaselineReport],
    top: usize,
) -> String {
    let mut output = String::new();
    output.push_str(&format!(
        "盘口条件窗口 Edge 报表 | windows={}\n",
        reports.len()
    ));
    if reports.is_empty() {
        output.push_str("没有可用窗口。\n");
        return output;
    }
    for window in reports {
        output.push_str(&format!(
            "\n[{} -> {}] 输入={} | 评估={}\n",
            window.window_start,
            window.window_end,
            window.report.input_rows,
            window.report.evaluated_rows
        ));
        if window.report.groups.is_empty() {
            output.push_str("没有满足样本门槛的组合。\n");
            continue;
        }
        for group in window.report.groups.iter().take(top) {
            output.push_str(&format!(
                "{} | {} | {} | {:?}->{:<4} | n={} | 条件EV={:+.3}R | 基准EV={:+.3}R | edge={:+.3}R\n",
                group.flow_state,
                group.cvd_trend,
                group.depth_pressure,
                group.trade_side,
                group.actual_side,
                group.samples,
                group.condition_ev_r,
                group.baseline_ev_r,
                group.edge_vs_baseline_r
            ));
        }
    }
    output
}

fn record_eligible(record: &MicrostructureMarkoutRecord, config: EdgeBaselineConfig) -> bool {
    record.horizon_sec == SETTLEMENT_HORIZON_SECS
        && record.raw_markout_bps.is_finite()
        && markout_is_timely(record, config)
        && (!config.high_confidence_only || record.data_confidence == "High")
        && (!config.execution_grade_only || record.execution_grade)
}

fn markout_is_timely(record: &MicrostructureMarkoutRecord, config: EdgeBaselineConfig) -> bool {
    record
        .markout_lag_ms
        .is_some_and(|lag_ms| lag_ms >= 0 && lag_ms <= config.max_markout_lag_ms)
}

fn has_complete_context(record: &MicrostructureMarkoutRecord) -> bool {
    is_modern_schema(record)
        && record.vp_10m_position != "Unknown"
        && record.market_session != "Unknown"
        && record
            .volatility_60s_bps
            .is_some_and(|value| value.is_finite())
        && record.sample_latency_ms.is_some()
        && record.sample_orderbook_age_ms.is_some()
}

fn is_modern_schema(record: &MicrostructureMarkoutRecord) -> bool {
    matches!(record.schema, MarkoutSchema::V2 | MarkoutSchema::V3)
}

fn group_signature(group: &EdgeBaselineGroup) -> String {
    format!(
        "{}|{}|{}|{:?}|{}|{}|{}|{}",
        group.flow_state,
        group.cvd_trend,
        group.depth_pressure,
        group.trade_side,
        group.actual_side,
        group.vp_10m_position,
        group.market_session,
        group.volatility_bucket,
    )
}

fn actual_side(cvd_trend: &str, trade_side: TradeSide) -> Option<DirectionalSide> {
    match (cvd_trend, trade_side) {
        ("Up", TradeSide::FollowCvd) | ("Down", TradeSide::ReverseCvd) => Some(DirectionalSide::Up),
        ("Down", TradeSide::FollowCvd) | ("Up", TradeSide::ReverseCvd) => {
            Some(DirectionalSide::Down)
        }
        _ => None,
    }
}

fn hour_bucket_ms(ts_ms: i64) -> String {
    format_time_ms((ts_ms / 3_600_000) * 3_600_000)
}

fn parse_sample_time_ms(sample_time: &str) -> Option<i64> {
    DateTime::parse_from_rfc3339(sample_time)
        .ok()
        .map(|dt| dt.with_timezone(&Utc).timestamp_millis())
}

fn format_time_ms(ts_ms: i64) -> String {
    DateTime::from_timestamp_millis(ts_ms)
        .unwrap_or_else(Utc::now)
        .to_rfc3339_opts(chrono::SecondsFormat::Secs, true)
}

fn parse_markout_record(
    fields: &[String],
    indexes: &HashMap<&str, usize>,
    schema: MarkoutSchema,
) -> anyhow::Result<MicrostructureMarkoutRecord> {
    let field = |name: &str| -> anyhow::Result<&str> {
        indexes
            .get(name)
            .and_then(|index| fields.get(*index))
            .map(String::as_str)
            .ok_or_else(|| anyhow::anyhow!("missing field `{name}`"))
    };
    let optional = |name: &str| -> Option<&str> {
        indexes
            .get(name)
            .and_then(|index| fields.get(*index))
            .map(String::as_str)
            .filter(|value| !value.trim().is_empty())
    };
    Ok(MicrostructureMarkoutRecord {
        schema,
        schema_version: optional("schema_version").unwrap_or_default().to_string(),
        feature_version: optional("feature_version").unwrap_or_default().to_string(),
        run_id: optional("run_id").unwrap_or_default().to_string(),
        observation_id: optional("observation_id").unwrap_or_default().to_string(),
        event_cluster_id: optional("event_cluster_id").unwrap_or_default().to_string(),
        sample_id: optional("sample_id").unwrap_or_default().to_string(),
        sample_time: field("sample_time")?.to_string(),
        target_markout_time: optional("target_markout_time")
            .or_else(|| optional("markout_time"))
            .unwrap_or_default()
            .to_string(),
        actual_markout_time: optional("actual_markout_time")
            .or_else(|| optional("markout_time"))
            .unwrap_or_default()
            .to_string(),
        markout_lag_ms: optional("markout_lag_ms").and_then(|value| value.parse().ok()),
        horizon_sec: field("horizon_sec")?.parse()?,
        raw_markout_bps: field("raw_markout_bps")?.parse()?,
        sample_type: field("sample_type")?.to_string(),
        flow_state: field("flow_state")?.to_string(),
        cvd_trend: field("cvd_trend")?.to_string(),
        depth_pressure: field("depth_pressure")?.to_string(),
        research_action: optional("research_action").unwrap_or("Unknown").to_string(),
        research_direction: optional("research_direction").unwrap_or("None").to_string(),
        research_reason: optional("research_reason").unwrap_or("Unknown").to_string(),
        data_confidence: field("data_confidence")?.to_string(),
        execution_grade: matches!(field("execution_grade")?, "true" | "TRUE" | "1"),
        vp_10m_poc: optional("vp_10m_poc").and_then(|value| value.parse().ok()),
        vp_10m_position: optional("vp_10m_position").unwrap_or("Unknown").to_string(),
        vp_10m_delta: optional("vp_10m_delta").and_then(|value| value.parse().ok()),
        market_session: optional("market_session").unwrap_or("Unknown").to_string(),
        volatility_60s_bps: optional("volatility_60s_bps").and_then(|value| value.parse().ok()),
        sample_latency_ms: optional("sample_latency_ms").and_then(|value| value.parse().ok()),
        sample_orderbook_age_ms: optional("sample_orderbook_age_ms")
            .and_then(|value| value.parse().ok()),
    })
}

fn normalized_context(value: &str) -> String {
    let value = value.trim();
    if value.is_empty() {
        "Unknown".to_string()
    } else {
        value.to_string()
    }
}

fn volatility_bucket(value: Option<f64>) -> &'static str {
    match value.filter(|value| value.is_finite()) {
        Some(value) if value < 2.0 => "Low",
        Some(value) if value < 5.0 => "Medium",
        Some(_) => "High",
        None => "Unknown",
    }
}

fn latency_bucket(value: Option<i64>) -> &'static str {
    match value {
        Some(value) if value <= 500 => "Fast",
        Some(value) if value <= 2_000 => "Tradable",
        Some(_) => "Slow",
        None => "Unknown",
    }
}

fn split_csv_line(line: &str) -> Vec<String> {
    let mut fields = Vec::new();
    let mut current = String::new();
    let mut chars = line.chars().peekable();
    let mut in_quotes = false;
    while let Some(ch) = chars.next() {
        match ch {
            '"' if in_quotes && chars.peek() == Some(&'"') => {
                current.push('"');
                chars.next();
            }
            '"' => in_quotes = !in_quotes,
            ',' if !in_quotes => {
                fields.push(current);
                current = String::new();
            }
            _ => current.push(ch),
        }
    }
    fields.push(current);
    fields
}

#[cfg(test)]
mod bootstrap_tests {
    use super::{BLOCK_BOOTSTRAP_MS, block_bootstrap_ci};

    #[test]
    fn block_bootstrap_varies_when_power_of_two_blocks_have_different_edges() {
        let points = (0..8)
            .map(|block| {
                (
                    block * BLOCK_BOOTSTRAP_MS,
                    if block < 4 { -0.5 } else { 0.9 },
                )
            })
            .collect::<Vec<_>>();

        let (lower, upper) = block_bootstrap_ci(&points);

        assert!(
            lower < upper,
            "bootstrap interval collapsed: {lower}..{upper}"
        );
        assert!(lower < 0.2 && upper > 0.2);
    }
}
