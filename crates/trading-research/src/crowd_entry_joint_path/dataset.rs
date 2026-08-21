use std::{
    collections::{HashMap, HashSet},
    fs::File,
    io::{BufRead, BufReader},
    path::Path,
};

use anyhow::{Context, ensure};
use chrono::{DateTime, NaiveDateTime, Utc};
use serde::{Deserialize, Serialize};

use trading_core::crowd_entry_joint_path::{
    JOINT_FRAME_SCHEMA_VERSION, JointDepthBehaviorStateV1, JointMarketFrameV1,
};

const TARGET_HORIZON_SECS: u64 = 600;
const FRAME_SLOT_MS: i64 = 5_000;
const MIN_CONTIGUOUS_GAP_MS: i64 = 4_000;
const MAX_CONTIGUOUS_GAP_MS: i64 = 7_500;
const MAX_MARKOUT_LAG_MS: i64 = 5_000;

pub const HISTORICAL_JOINT_PATH_FEATURE_NAMES_V1: &[&str] = &[
    "log_return_5s",
    "return_10s",
    "return_30s",
    "return_60s",
    "cvd_60s",
    "flow_decay_score",
    "depth_pressure",
    "order_book_age_ms",
    "realized_volatility",
    "jump_score",
    "data_quality",
    "bid_pulling_share",
    "ask_pulling_share",
    "bid_refill_share",
    "ask_refill_share",
    "cancel_to_execute_log_ratio",
    "add_to_cancel_log_ratio",
    "execution_share",
    "bid_add_then_cancel_share",
    "ask_add_then_cancel_share",
    "bid_cancel_then_refill_share",
    "ask_cancel_then_refill_share",
    "max_churn_score",
    "max_vacuum_score",
    "rapid_execution",
    "suspected_spoof_liquidity",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum JointFrameOutcomeV1 {
    Up,
    Down,
    Tie,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct JointFrameTargetV1 {
    pub target_ts_ms: i64,
    pub future_price: f64,
    pub raw_markout_bps: f64,
    pub outcome: JointFrameOutcomeV1,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct JointFrameSampleV1 {
    pub run_id: String,
    pub observation_id: String,
    pub event_cluster_id: String,
    pub frame: JointMarketFrameV1,
    pub target: JointFrameTargetV1,
}

impl JointFrameSampleV1 {
    pub fn feature_cutoff_ms(&self) -> i64 {
        self.frame.end_ts_ms
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct JointFrameDatasetSummaryV1 {
    pub input_state_rows: usize,
    pub input_markout_rows: usize,
    pub invalid_markout_rows: usize,
    pub non_periodic_state_rows: usize,
    pub duplicate_state_rows: usize,
    pub invalid_quality_state_rows: usize,
    pub missing_depth_behavior_rows: usize,
    pub broken_sequences: usize,
    pub missing_target_rows: usize,
    pub misaligned_target_rows: usize,
    pub late_target_rows: usize,
    pub kept_frames: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct JointFrameDatasetV1 {
    pub samples: Vec<JointFrameSampleV1>,
    pub summary: JointFrameDatasetSummaryV1,
}

#[derive(Debug, Clone)]
struct StateRow {
    run_id: String,
    observation_id: String,
    event_cluster_id: String,
    sample_ts_ms: i64,
    price: f64,
    data_confidence: String,
    execution_grade: bool,
    cvd_trend: String,
    cvd_delta_60s: f64,
    flow_state: String,
    flow_decay_score: f64,
    price_change_10s_bps: f64,
    price_change_30s_bps: f64,
    price_change_60s_bps: f64,
    depth_pressure: String,
    orderbook_age_ms: i64,
    missing_feeds: String,
    depth_behavior: JointDepthBehaviorStateV1,
}

enum ParsedStateRow {
    Periodic(StateRow),
    NonPeriodic,
    MissingDepthBehavior,
    Invalid,
}

#[derive(Debug, Clone)]
struct MarkoutRow {
    target_ts_ms: i64,
    future_price: f64,
    raw_markout_bps: f64,
    volatility_60s_bps: f64,
    markout_lag_ms: i64,
}

enum ParsedMarkoutRow {
    Eligible(String, MarkoutRow),
    Ignored,
    Invalid,
}

pub fn build_joint_frame_dataset(
    state_path: impl AsRef<Path>,
    markout_path: impl AsRef<Path>,
) -> anyhow::Result<JointFrameDatasetV1> {
    let state_path = state_path.as_ref();
    let markout_path = markout_path.as_ref();
    let mut summary = JointFrameDatasetSummaryV1::default();
    let markouts = load_markouts(markout_path, &mut summary)?;
    let mut states = load_states(state_path, &mut summary)?;
    states.sort_by(|left, right| {
        left.run_id
            .cmp(&right.run_id)
            .then(left.sample_ts_ms.cmp(&right.sample_ts_ms))
            .then(left.observation_id.cmp(&right.observation_id))
    });

    let mut seen_slots = HashSet::new();
    let mut periodic_states = Vec::new();
    for state in states {
        if !state_is_usable(&state) {
            summary.invalid_quality_state_rows += 1;
            continue;
        }
        let slot = state.sample_ts_ms.div_euclid(FRAME_SLOT_MS);
        if !seen_slots.insert((state.run_id.clone(), slot)) {
            summary.duplicate_state_rows += 1;
            continue;
        }
        periodic_states.push(state);
    }

    let mut samples = Vec::new();
    let mut previous: Option<StateRow> = None;
    let mut sequence_number = 0_u64;
    let mut frame_index = 0_u64;
    for state in periodic_states {
        let Some(prior) = previous.take() else {
            previous = Some(state);
            continue;
        };
        let same_run = prior.run_id == state.run_id;
        let gap_ms = state.sample_ts_ms - prior.sample_ts_ms;
        let contiguous =
            same_run && (MIN_CONTIGUOUS_GAP_MS..=MAX_CONTIGUOUS_GAP_MS).contains(&gap_ms);
        if !contiguous {
            if same_run {
                summary.broken_sequences += 1;
                sequence_number += 1;
            } else {
                sequence_number = 0;
            }
            frame_index = 0;
            previous = Some(state);
            continue;
        }
        frame_index += 1;
        let Some(markout) = markouts.get(&state.observation_id) else {
            summary.missing_target_rows += 1;
            previous = Some(state);
            continue;
        };
        if markout.markout_lag_ms < 0 || markout.markout_lag_ms > MAX_MARKOUT_LAG_MS {
            summary.late_target_rows += 1;
            previous = Some(state);
            continue;
        }
        let canonical_target_ts_ms = state.sample_ts_ms + (TARGET_HORIZON_SECS as i64 * 1_000);
        if (markout.target_ts_ms - canonical_target_ts_ms).abs() > 1_000 {
            summary.misaligned_target_rows += 1;
            previous = Some(state);
            continue;
        }
        let frame = frame_from_rows(&prior, &state, markout, sequence_number, frame_index)?;
        let outcome = if markout.future_price > state.price {
            JointFrameOutcomeV1::Up
        } else if markout.future_price < state.price {
            JointFrameOutcomeV1::Down
        } else {
            JointFrameOutcomeV1::Tie
        };
        samples.push(JointFrameSampleV1 {
            run_id: state.run_id.clone(),
            observation_id: state.observation_id.clone(),
            event_cluster_id: state.event_cluster_id.clone(),
            frame,
            target: JointFrameTargetV1 {
                target_ts_ms: canonical_target_ts_ms,
                future_price: markout.future_price,
                raw_markout_bps: markout.raw_markout_bps,
                outcome,
            },
        });
        previous = Some(state);
    }
    summary.kept_frames = samples.len();
    Ok(JointFrameDatasetV1 { samples, summary })
}

fn frame_from_rows(
    prior: &StateRow,
    state: &StateRow,
    markout: &MarkoutRow,
    sequence_number: u64,
    frame_index: u64,
) -> anyhow::Result<JointMarketFrameV1> {
    ensure!(prior.price > 0.0, "prior price must be positive");
    let log_return_5s = (state.price / prior.price).ln();
    let realized_volatility = markout.volatility_60s_bps / 10_000.0;
    let jump_score = log_return_5s.abs() / realized_volatility.max(1e-8);
    let frame = JointMarketFrameV1 {
        schema_version: JOINT_FRAME_SCHEMA_VERSION.to_owned(),
        sequence_id: format!("{}:sequence:{sequence_number}", state.run_id),
        frame_index,
        end_ts_ms: state.sample_ts_ms,
        mid_price: state.price,
        log_return_5s,
        return_10s: bps_to_log_return(state.price_change_10s_bps)?,
        return_30s: bps_to_log_return(state.price_change_30s_bps)?,
        return_60s: bps_to_log_return(state.price_change_60s_bps)?,
        aggressive_buy_qty: None,
        aggressive_sell_qty: None,
        trade_qty: None,
        cvd_60s: state.cvd_delta_60s,
        flow_imbalance: None,
        flow_state: state.flow_state.clone(),
        flow_decay_score: state.flow_decay_score,
        cvd_trend: state.cvd_trend.clone(),
        bid_depth_near: None,
        ask_depth_near: None,
        depth_pressure: depth_pressure_score(&state.depth_pressure),
        spread_bps: None,
        order_book_age_ms: state.orderbook_age_ms,
        realized_volatility,
        jump_score,
        data_quality: data_quality_score(&state.data_confidence, state.execution_grade),
        depth_behavior: Some(state.depth_behavior.clone()),
        open_interest: None,
        open_interest_change: None,
        liquidation_buy_qty: None,
        liquidation_sell_qty: None,
    };
    frame.validate()?;
    Ok(frame)
}

fn load_states(
    path: &Path,
    summary: &mut JointFrameDatasetSummaryV1,
) -> anyhow::Result<Vec<StateRow>> {
    let rows = visit_csv(path, |fields, indexes, line_number| {
        summary.input_state_rows += 1;
        parse_state_row(fields, indexes)
            .with_context(|| format!("failed to parse {} line {line_number}", path.display()))
    })?;
    let mut states = Vec::new();
    for row in rows {
        match row {
            ParsedStateRow::Periodic(state) => states.push(state),
            ParsedStateRow::NonPeriodic => summary.non_periodic_state_rows += 1,
            ParsedStateRow::MissingDepthBehavior => summary.missing_depth_behavior_rows += 1,
            ParsedStateRow::Invalid => summary.invalid_quality_state_rows += 1,
        }
    }
    Ok(states)
}

fn load_markouts(
    path: &Path,
    summary: &mut JointFrameDatasetSummaryV1,
) -> anyhow::Result<HashMap<String, MarkoutRow>> {
    let rows = visit_csv(path, |fields, indexes, line_number| {
        summary.input_markout_rows += 1;
        parse_markout_row(fields, indexes)
            .with_context(|| format!("failed to parse {} line {line_number}", path.display()))
    })?;
    let mut by_observation = HashMap::<String, MarkoutRow>::new();
    for parsed in rows {
        match parsed {
            ParsedMarkoutRow::Eligible(observation_id, row) => {
                match by_observation.get(&observation_id) {
                    Some(existing) if existing.markout_lag_ms <= row.markout_lag_ms => {}
                    _ => {
                        by_observation.insert(observation_id, row);
                    }
                }
            }
            ParsedMarkoutRow::Ignored => {}
            ParsedMarkoutRow::Invalid => summary.invalid_markout_rows += 1,
        }
    }
    Ok(by_observation)
}

fn visit_csv<T>(
    path: &Path,
    mut parse: impl FnMut(&[String], &HashMap<String, usize>, usize) -> anyhow::Result<T>,
) -> anyhow::Result<Vec<T>> {
    let file = File::open(path).with_context(|| format!("failed to open {}", path.display()))?;
    let mut lines = BufReader::new(file).lines();
    let header = lines
        .next()
        .transpose()
        .with_context(|| format!("failed to read header from {}", path.display()))?
        .ok_or_else(|| anyhow::anyhow!("empty csv {}", path.display()))?;
    let indexes = split_csv_line(&header)
        .into_iter()
        .enumerate()
        .map(|(index, name)| (name, index))
        .collect::<HashMap<_, _>>();
    let mut rows = Vec::new();
    for (line_index, line) in lines.enumerate() {
        let line_number = line_index + 2;
        let line =
            line.with_context(|| format!("failed to read {} line {line_number}", path.display()))?;
        if line.trim().is_empty() {
            continue;
        }
        let fields = split_csv_line(&line);
        rows.push(parse(&fields, &indexes, line_number)?);
    }
    Ok(rows)
}

fn parse_state_row(
    fields: &[String],
    indexes: &HashMap<String, usize>,
) -> anyhow::Result<ParsedStateRow> {
    let field = |name: &str| csv_field(fields, indexes, name);
    let sample_type = field("sample_type")?;
    if !sample_type.eq_ignore_ascii_case("periodic") {
        return Ok(ParsedStateRow::NonPeriodic);
    }
    const DEPTH_FIELDS: &[&str] = &[
        "depth_behavior_observed_at_ms",
        "depth_behavior_window_secs",
        "depth_behavior_row_count",
        "bid_pulling_count",
        "ask_pulling_count",
        "bid_refill_count",
        "ask_refill_count",
        "execute_count",
        "cancel_qty_est",
        "add_qty",
        "execute_qty_est",
        "max_churn_score",
        "max_vacuum_score",
        "bid_add_then_cancel_share",
        "ask_add_then_cancel_share",
        "bid_cancel_then_refill_share",
        "ask_cancel_then_refill_share",
        "rapid_execution",
        "suspected_spoof_liquidity",
    ];
    if DEPTH_FIELDS.iter().any(|name| !indexes.contains_key(*name)) {
        return Ok(ParsedStateRow::MissingDepthBehavior);
    }
    let parsed = (|| -> anyhow::Result<StateRow> {
        let row_count = field("depth_behavior_row_count")?.parse::<usize>()?;
        ensure!(row_count > 0, "depth behavior row count is zero");
        let rows = row_count as f64;
        let share = |name: &str| -> anyhow::Result<f64> {
            let count = field(name)?.parse::<usize>()?;
            Ok((count as f64 / rows).clamp(0.0, 1.0))
        };
        let continuous_share = |name: &str| -> anyhow::Result<f64> {
            let value = field(name)?.parse::<f64>()?;
            ensure!(
                value.is_finite() && (0.0..=1.0).contains(&value),
                "{name} is not within [0, 1]"
            );
            Ok(value)
        };
        let cancel_qty = field("cancel_qty_est")?.parse::<f64>()?;
        let add_qty = field("add_qty")?.parse::<f64>()?;
        let execute_qty = field("execute_qty_est")?.parse::<f64>()?;
        ensure!(
            [cancel_qty, add_qty, execute_qty]
                .into_iter()
                .all(|value| value.is_finite() && value >= 0.0),
            "depth behavior quantities are invalid"
        );
        Ok(StateRow {
            run_id: field("run_id")?.to_owned(),
            observation_id: field("observation_id")?.to_owned(),
            event_cluster_id: field("event_cluster_id")?.to_owned(),
            sample_ts_ms: parse_time_ms(field("sample_time")?)?,
            price: field("price")?.parse()?,
            data_confidence: field("data_confidence")?.to_owned(),
            execution_grade: parse_bool(field("execution_grade")?),
            cvd_trend: field("cvd_trend")?.to_owned(),
            cvd_delta_60s: field("cvd_delta_60s")?.parse()?,
            flow_state: field("flow_state")?.to_owned(),
            flow_decay_score: field("flow_decay_score")?.parse()?,
            price_change_10s_bps: field("price_change_10s_bps")?.parse()?,
            price_change_30s_bps: field("price_change_30s_bps")?.parse()?,
            price_change_60s_bps: field("price_change_60s_bps")?.parse()?,
            depth_pressure: field("depth_pressure")?.to_owned(),
            orderbook_age_ms: field("orderbook_age_ms")?.parse()?,
            missing_feeds: field("missing_feeds")?.to_owned(),
            depth_behavior: JointDepthBehaviorStateV1 {
                observed_at_ms: field("depth_behavior_observed_at_ms")?.parse()?,
                source_window_secs: field("depth_behavior_window_secs")?.parse()?,
                bid_pulling_share: share("bid_pulling_count")?,
                ask_pulling_share: share("ask_pulling_count")?,
                bid_refill_share: share("bid_refill_count")?,
                ask_refill_share: share("ask_refill_count")?,
                cancel_to_execute_log_ratio: ((cancel_qty + 1.0) / (execute_qty + 1.0)).ln(),
                add_to_cancel_log_ratio: ((add_qty + 1.0) / (cancel_qty + 1.0)).ln(),
                execution_share: share("execute_count")?,
                bid_add_then_cancel_share: continuous_share("bid_add_then_cancel_share")?,
                ask_add_then_cancel_share: continuous_share("ask_add_then_cancel_share")?,
                bid_cancel_then_refill_share: continuous_share("bid_cancel_then_refill_share")?,
                ask_cancel_then_refill_share: continuous_share("ask_cancel_then_refill_share")?,
                max_churn_score: field("max_churn_score")?.parse()?,
                max_vacuum_score: field("max_vacuum_score")?.parse()?,
                rapid_execution: parse_bool(field("rapid_execution")?),
                suspected_spoof_liquidity: parse_bool(field("suspected_spoof_liquidity")?),
            },
        })
    })();
    Ok(match parsed {
        Ok(state) => ParsedStateRow::Periodic(state),
        Err(_) => ParsedStateRow::Invalid,
    })
}

fn parse_markout_row(
    fields: &[String],
    indexes: &HashMap<String, usize>,
) -> anyhow::Result<ParsedMarkoutRow> {
    let field = |name: &str| csv_field(fields, indexes, name);
    if field("horizon_sec")?.parse::<u64>()? != TARGET_HORIZON_SECS
        || !field("sample_type")?.eq_ignore_ascii_case("periodic")
    {
        return Ok(ParsedMarkoutRow::Ignored);
    }
    let parsed = (|| -> anyhow::Result<(String, MarkoutRow)> {
        let observation_id = field("observation_id")?.trim();
        ensure!(!observation_id.is_empty(), "observation_id is empty");
        let future_price = field("future_price")?.parse::<f64>()?;
        let raw_markout_bps = field("raw_markout_bps")?.parse::<f64>()?;
        let volatility_60s_bps = field("volatility_60s_bps")?.parse::<f64>()?;
        ensure!(
            future_price.is_finite() && future_price > 0.0,
            "future price is invalid"
        );
        ensure!(raw_markout_bps.is_finite(), "raw markout is invalid");
        ensure!(
            volatility_60s_bps.is_finite() && volatility_60s_bps >= 0.0,
            "sample-time volatility is invalid"
        );
        Ok((
            observation_id.to_owned(),
            MarkoutRow {
                target_ts_ms: parse_time_ms(field("target_markout_time")?)?,
                future_price,
                raw_markout_bps,
                volatility_60s_bps,
                markout_lag_ms: field("markout_lag_ms")?.parse()?,
            },
        ))
    })();
    Ok(match parsed {
        Ok((observation_id, row)) => ParsedMarkoutRow::Eligible(observation_id, row),
        Err(_) => ParsedMarkoutRow::Invalid,
    })
}

fn csv_field<'a>(
    fields: &'a [String],
    indexes: &HashMap<String, usize>,
    name: &str,
) -> anyhow::Result<&'a str> {
    indexes
        .get(name)
        .and_then(|index| fields.get(*index))
        .map(String::as_str)
        .ok_or_else(|| anyhow::anyhow!("missing required csv field `{name}`"))
}

fn state_is_usable(state: &StateRow) -> bool {
    state.sample_ts_ms > 0
        && state.price.is_finite()
        && state.price > 0.0
        && state.cvd_delta_60s.is_finite()
        && state.flow_decay_score.is_finite()
        && (-1.0..=1.0).contains(&state.flow_decay_score)
        && state.price_change_10s_bps.is_finite()
        && state.price_change_30s_bps.is_finite()
        && state.price_change_60s_bps.is_finite()
        && state.orderbook_age_ms >= 0
        && state.missing_feeds.trim().is_empty()
}

fn parse_bool(value: &str) -> bool {
    matches!(value, "true" | "TRUE" | "1")
}

fn parse_time_ms(value: &str) -> anyhow::Result<i64> {
    if let Ok(value) = DateTime::parse_from_rfc3339(value) {
        return Ok(value.with_timezone(&Utc).timestamp_millis());
    }
    if let Ok(value) = NaiveDateTime::parse_from_str(value, "%Y%m%dT%H%M%S%.fZ") {
        return Ok(value.and_utc().timestamp_millis());
    }
    let value = NaiveDateTime::parse_from_str(value, "%Y%m%dT%H%M%SZ")
        .with_context(|| format!("invalid timestamp `{value}`"))?;
    Ok(value.and_utc().timestamp_millis())
}

fn bps_to_log_return(value: f64) -> anyhow::Result<f64> {
    ensure!(value.is_finite(), "price change bps is not finite");
    let gross_return = 1.0 + value / 10_000.0;
    ensure!(
        gross_return > 0.0,
        "price change bps implies non-positive price"
    );
    Ok(gross_return.ln())
}

fn depth_pressure_score(value: &str) -> f64 {
    let normalized = value.to_ascii_lowercase();
    if normalized.contains("buy") || normalized.contains("bid") {
        1.0
    } else if normalized.contains("sell") || normalized.contains("ask") {
        -1.0
    } else {
        0.0
    }
}

fn data_quality_score(confidence: &str, execution_grade: bool) -> f64 {
    let confidence_score: f64 = match confidence.to_ascii_lowercase().as_str() {
        "high" => 1.0,
        "medium" => 0.7,
        "low" => 0.4,
        _ => 0.2,
    };
    if execution_grade {
        confidence_score
    } else {
        confidence_score.min(0.6)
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
