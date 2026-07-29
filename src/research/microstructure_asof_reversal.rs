use std::collections::BTreeMap;

use chrono::{DateTime, Utc};
use serde::Serialize;

use super::microstructure_edge::{MarkoutSchema, MicrostructureMarkoutRecord, TradeSide};

const BLOCK_MS: i64 = 600_000;
const BOOTSTRAP_ITERATIONS: usize = 1_000;

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct AsOfReversalConfig {
    pub min_samples: usize,
    pub min_baseline_samples: usize,
    pub horizons_sec: Vec<u64>,
    pub cluster_gap_sec: u64,
    pub high_confidence_only: bool,
    pub execution_grade_only: bool,
    pub max_markout_lag_ms: i64,
    #[serde(skip)]
    pub candidate_window_ms: Option<(i64, i64)>,
}

impl Default for AsOfReversalConfig {
    fn default() -> Self {
        Self {
            min_samples: 20,
            min_baseline_samples: 20,
            horizons_sec: vec![30, 60, 180, 600],
            cluster_gap_sec: 15,
            high_confidence_only: true,
            execution_grade_only: true,
            max_markout_lag_ms: 5_000,
            candidate_window_ms: None,
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct AsOfReversalReport {
    pub report_kind: &'static str,
    pub signal_time_field: &'static str,
    pub generated_at: String,
    pub input_rows: usize,
    pub eligible_rows: usize,
    pub clustered_rows: usize,
    pub groups: Vec<AsOfReversalGroup>,
}

#[derive(Debug, Clone, Serialize)]
pub struct AsOfReversalGroup {
    pub flow_state: String,
    pub cvd_trend: String,
    pub depth_pressure: String,
    pub trade_side: TradeSide,
    pub implied_side: String,
    pub horizon_sec: u64,
    pub first_signal_time: String,
    pub last_signal_time: String,
    pub samples: usize,
    pub hypothesis_wins: usize,
    pub hypothesis_win_rate: f64,
    pub reversal_count: usize,
    pub reversal_rate: f64,
    pub baseline_observations: usize,
    pub baseline_samples: usize,
    pub baseline_reversal_count: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub baseline_reversal_rate: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reversal_uplift: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub uplift_ci_lower: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub uplift_ci_upper: Option<f64>,
}

#[derive(Debug, Clone)]
struct EligibleRecord<'a> {
    sample_ts_ms: i64,
    actual_ts_ms: i64,
    record: &'a MicrostructureMarkoutRecord,
}

#[derive(Debug, Clone, Default)]
struct GroupAccumulator {
    first_signal_ts_ms: Option<i64>,
    last_signal_ts_ms: Option<i64>,
    samples: usize,
    hypothesis_wins: usize,
    reversal_count: usize,
    baseline_observations: usize,
    baseline_samples: usize,
    baseline_reversal_count: usize,
    uplift_points: Vec<(i64, f64)>,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct GroupKey {
    flow_state: String,
    cvd_trend: String,
    depth_pressure: String,
    trade_side: TradeSide,
    implied_side: String,
    horizon_sec: u64,
    vp_10m_position: String,
    market_session: String,
    volatility_bucket: String,
    latency_bucket: String,
}

pub fn build_asof_reversal_report(
    records: &[MicrostructureMarkoutRecord],
    config: AsOfReversalConfig,
) -> AsOfReversalReport {
    let eligible = records
        .iter()
        .filter_map(|record| {
            if !eligible_record(record, &config) {
                return None;
            }
            Some(EligibleRecord {
                sample_ts_ms: parse_time_ms(&record.sample_time)?,
                actual_ts_ms: parse_time_ms(&record.actual_markout_time)?,
                record,
            })
        })
        .collect::<Vec<_>>();
    let mut eligible = eligible;
    eligible.sort_by_key(|row| row.sample_ts_ms);
    let clustered = cluster_records(&eligible, config.cluster_gap_sec.max(1) as i64 * 1_000);
    let candidates = clustered
        .iter()
        .filter(|row| {
            config
                .candidate_window_ms
                .is_none_or(|(start, end)| row.sample_ts_ms >= start && row.sample_ts_ms < end)
        })
        .collect::<Vec<_>>();

    let mut groups = BTreeMap::<GroupKey, GroupAccumulator>::new();
    for candidate in &candidates {
        let Some(cvd_side) = directional_side(candidate.record.cvd_trend.as_str()) else {
            continue;
        };
        let Some(candidate_context_key) = context_key(candidate.record) else {
            continue;
        };
        let prior = clustered
            .iter()
            .filter(|previous| {
                previous.actual_ts_ms <= candidate.sample_ts_ms
                    && previous.record.horizon_sec == candidate.record.horizon_sec
                    && context_key(previous.record).as_deref()
                        == Some(candidate_context_key.as_str())
            })
            .collect::<Vec<_>>();
        let baseline = if !prior.is_empty() && prior.len() >= config.min_baseline_samples {
            Some((
                prior.len(),
                prior
                    .iter()
                    .filter(|row| is_reversal(row.record, cvd_side))
                    .count(),
            ))
        } else {
            None
        };

        for trade_side in [TradeSide::FollowCvd, TradeSide::ReverseCvd] {
            let Some(implied_side) = implied_side(candidate.record.cvd_trend.as_str(), trade_side)
            else {
                continue;
            };
            let key = GroupKey {
                flow_state: candidate.record.flow_state.clone(),
                cvd_trend: candidate.record.cvd_trend.clone(),
                depth_pressure: candidate.record.depth_pressure.clone(),
                trade_side,
                implied_side: side_label(implied_side).to_string(),
                horizon_sec: candidate.record.horizon_sec,
                vp_10m_position: normalized(candidate.record.vp_10m_position.as_str()),
                market_session: normalized(candidate.record.market_session.as_str()),
                volatility_bucket: volatility_bucket(candidate.record.volatility_60s_bps)
                    .to_string(),
                latency_bucket: latency_bucket(candidate.record.sample_latency_ms).to_string(),
            };
            let accumulator = groups.entry(key).or_default();
            accumulator.samples += 1;
            accumulator.first_signal_ts_ms = Some(
                accumulator
                    .first_signal_ts_ms
                    .map_or(candidate.sample_ts_ms, |value| {
                        value.min(candidate.sample_ts_ms)
                    }),
            );
            accumulator.last_signal_ts_ms = Some(
                accumulator
                    .last_signal_ts_ms
                    .map_or(candidate.sample_ts_ms, |value| {
                        value.max(candidate.sample_ts_ms)
                    }),
            );
            accumulator.hypothesis_wins +=
                usize::from(signed_bps(implied_side, candidate.record.raw_markout_bps) > 0.0);
            accumulator.reversal_count += usize::from(is_reversal(candidate.record, cvd_side));
            if let Some((baseline_samples, baseline_reversals)) = baseline {
                accumulator.baseline_observations += 1;
                accumulator.baseline_samples += baseline_samples;
                accumulator.baseline_reversal_count += baseline_reversals;
                let baseline_rate = baseline_reversals as f64 / baseline_samples as f64;
                let candidate_reversal =
                    usize::from(is_reversal(candidate.record, cvd_side)) as f64;
                accumulator
                    .uplift_points
                    .push((candidate.sample_ts_ms, candidate_reversal - baseline_rate));
            }
        }
    }

    let mut output = groups
        .into_iter()
        .filter(|(_, accumulator)| accumulator.samples >= config.min_samples)
        .map(|(key, accumulator)| {
            let baseline_reversal_rate = (accumulator.baseline_samples > 0).then(|| {
                accumulator.baseline_reversal_count as f64 / accumulator.baseline_samples as f64
            });
            let reversal_rate = accumulator.reversal_count as f64 / accumulator.samples as f64;
            let reversal_uplift = baseline_reversal_rate.map(|rate| reversal_rate - rate);
            let (uplift_ci_lower, uplift_ci_upper) = if accumulator.uplift_points.is_empty() {
                (None, None)
            } else {
                let (lower, upper) = block_bootstrap_ci(&accumulator.uplift_points);
                (Some(lower), Some(upper))
            };
            AsOfReversalGroup {
                flow_state: key.flow_state,
                cvd_trend: key.cvd_trend,
                depth_pressure: key.depth_pressure,
                trade_side: key.trade_side,
                implied_side: key.implied_side,
                horizon_sec: key.horizon_sec,
                first_signal_time: format_time_ms(
                    accumulator.first_signal_ts_ms.unwrap_or_default(),
                ),
                last_signal_time: format_time_ms(accumulator.last_signal_ts_ms.unwrap_or_default()),
                samples: accumulator.samples,
                hypothesis_wins: accumulator.hypothesis_wins,
                hypothesis_win_rate: accumulator.hypothesis_wins as f64
                    / accumulator.samples as f64,
                reversal_count: accumulator.reversal_count,
                reversal_rate,
                baseline_observations: accumulator.baseline_observations,
                baseline_samples: accumulator.baseline_samples,
                baseline_reversal_count: accumulator.baseline_reversal_count,
                baseline_reversal_rate,
                reversal_uplift,
                uplift_ci_lower,
                uplift_ci_upper,
            }
        })
        .collect::<Vec<_>>();
    output.sort_by(|a, b| {
        a.horizon_sec
            .cmp(&b.horizon_sec)
            .then_with(|| {
                b.reversal_uplift
                    .unwrap_or(f64::NEG_INFINITY)
                    .total_cmp(&a.reversal_uplift.unwrap_or(f64::NEG_INFINITY))
            })
            .then_with(|| b.samples.cmp(&a.samples))
    });

    AsOfReversalReport {
        report_kind: "asof_reversal_signal_report",
        signal_time_field: "sample_time",
        generated_at: Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true),
        input_rows: records.len(),
        eligible_rows: eligible.len(),
        clustered_rows: candidates.len(),
        groups: output,
    }
}

fn eligible_record(record: &MicrostructureMarkoutRecord, config: &AsOfReversalConfig) -> bool {
    (record.schema == MarkoutSchema::V2 || record.schema == MarkoutSchema::V3)
        && config.horizons_sec.contains(&record.horizon_sec)
        && record.raw_markout_bps.is_finite()
        && record.actual_markout_time.trim().len() > 0
        && record
            .markout_lag_ms
            .is_some_and(|lag| lag >= 0 && lag <= config.max_markout_lag_ms)
        && (!config.high_confidence_only || record.data_confidence == "High")
        && (!config.execution_grade_only || record.execution_grade)
        && record.vp_10m_position != "Unknown"
        && record.market_session != "Unknown"
        && record.volatility_60s_bps.is_some_and(f64::is_finite)
        && record.sample_latency_ms.is_some()
        && record.sample_orderbook_age_ms.is_some()
}

fn cluster_records<'a>(
    records: &[EligibleRecord<'a>],
    cluster_gap_ms: i64,
) -> Vec<EligibleRecord<'a>> {
    let mut clustered = Vec::new();
    let mut previous: Option<&EligibleRecord<'a>> = None;
    for record in records {
        let same_context = previous.is_some_and(|prior| {
            record.sample_ts_ms - prior.sample_ts_ms <= cluster_gap_ms
                && context_key(prior.record) == context_key(record.record)
                && prior.record.flow_state == record.record.flow_state
        });
        if !same_context {
            clustered.push(record.clone());
        }
        previous = Some(record);
    }
    clustered
}

fn context_key(record: &MicrostructureMarkoutRecord) -> Option<String> {
    Some(format!(
        "{}|{}|{}|{}|{}|{}|{}",
        record.cvd_trend,
        record.depth_pressure,
        normalized(&record.vp_10m_position),
        normalized(&record.market_session),
        volatility_bucket(record.volatility_60s_bps),
        latency_bucket(record.sample_latency_ms),
        record.horizon_sec,
    ))
}

fn directional_side(cvd_trend: &str) -> Option<DirectionalSide> {
    match cvd_trend {
        "Up" => Some(DirectionalSide::Up),
        "Down" => Some(DirectionalSide::Down),
        _ => None,
    }
}

fn implied_side(cvd_trend: &str, trade_side: TradeSide) -> Option<DirectionalSide> {
    match (cvd_trend, trade_side) {
        ("Up", TradeSide::FollowCvd) | ("Down", TradeSide::ReverseCvd) => Some(DirectionalSide::Up),
        ("Down", TradeSide::FollowCvd) | ("Up", TradeSide::ReverseCvd) => {
            Some(DirectionalSide::Down)
        }
        _ => None,
    }
}

#[derive(Debug, Clone, Copy)]
enum DirectionalSide {
    Up,
    Down,
}

fn signed_bps(side: DirectionalSide, raw_bps: f64) -> f64 {
    match side {
        DirectionalSide::Up => raw_bps,
        DirectionalSide::Down => -raw_bps,
    }
}

fn side_label(side: DirectionalSide) -> &'static str {
    match side {
        DirectionalSide::Up => "Up",
        DirectionalSide::Down => "Down",
    }
}

fn is_reversal(record: &MicrostructureMarkoutRecord, cvd_side: DirectionalSide) -> bool {
    signed_bps(cvd_side, record.raw_markout_bps) < 0.0
}

fn normalized(value: &str) -> String {
    if value.trim().is_empty() {
        "Unknown".to_string()
    } else {
        value.trim().to_string()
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
        Some(value) if value <= 2_000 => "Normal",
        Some(_) => "Slow",
        None => "Unknown",
    }
}

fn parse_time_ms(value: &str) -> Option<i64> {
    DateTime::parse_from_rfc3339(value)
        .ok()
        .map(|date| date.with_timezone(&Utc).timestamp_millis())
}

fn format_time_ms(value: i64) -> String {
    DateTime::from_timestamp_millis(value)
        .unwrap_or_else(Utc::now)
        .to_rfc3339_opts(chrono::SecondsFormat::Secs, true)
}

fn block_bootstrap_ci(points: &[(i64, f64)]) -> (f64, f64) {
    let mut blocks = BTreeMap::<i64, Vec<f64>>::new();
    for (timestamp, value) in points {
        blocks.entry(timestamp / BLOCK_MS).or_default().push(*value);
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
            sum += block_means[((random >> 32) as usize) % block_means.len()];
        }
        estimates.push(sum / block_means.len() as f64);
    }
    estimates.sort_by(f64::total_cmp);
    let lower = ((BOOTSTRAP_ITERATIONS as f64) * 0.025).floor() as usize;
    let upper = (((BOOTSTRAP_ITERATIONS as f64) * 0.975).ceil() as usize)
        .saturating_sub(1)
        .min(estimates.len() - 1);
    (estimates[lower], estimates[upper])
}
