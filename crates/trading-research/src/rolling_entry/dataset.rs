use super::contracts::{
    DECISION_OFFSET_MS, PathOutcome, RollingEntryIdentity, TradeReference, path_outcome,
    select_reference,
};
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

pub const FEATURE_PROTOCOL: &str = "rolling_entry_features.v2";
pub const MICRO_HORIZONS_SECONDS: [i64; 6] = [5, 15, 30, 60, 120, 180];
pub const CLOSED_CANDLE_LAGS: usize = 6;
pub const REGIME_CANDLE_WINDOWS: [usize; 3] = [5, 10, 20];
const CANDLE_MS: i64 = 60_000;
const REQUIRED_HISTORY_MS: i64 = 20 * CANDLE_MS;

pub fn timeline_feature_names() -> Vec<String> {
    MICRO_HORIZONS_SECONDS
        .into_iter()
        .flat_map(|seconds| {
            [
                "trade_count_log",
                "quote_volume_log",
                "signed_notional_ratio",
                "displacement_bps",
                "range_bps",
                "path_length_bps",
                "efficiency",
            ]
            .map(|name| format!("micro_{seconds}s_{name}"))
        })
        .collect()
}

pub fn candle_feature_names() -> Vec<String> {
    let mut names = (1..=CLOSED_CANDLE_LAGS)
        .flat_map(|lag| {
            [
                "return_bps",
                "range_bps",
                "upper_wick_fraction",
                "lower_wick_fraction",
                "close_location",
                "quote_volume_log",
                "signed_notional_ratio",
            ]
            .map(|name| format!("closed_1m_lag{lag}_{name}"))
        })
        .collect::<Vec<_>>();
    names.extend(REGIME_CANDLE_WINDOWS.into_iter().flat_map(|minutes| {
        [
            "return_bps",
            "range_bps",
            "realized_volatility_bps",
            "path_efficiency",
            "direction_change_ratio",
            "quote_volume_log",
            "signed_notional_ratio",
        ]
        .map(|name| format!("regime_{minutes}m_{name}"))
    }));
    names
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct FrozenRollingContext {
    pub window_start_ms: i64,
    pub feature_as_of_ms: i64,
    pub fixed_window_probability: f64,
    pub fixed_context: Vec<f64>,
    pub depth: Option<Vec<f64>>,
    pub depth_rejection: Option<String>,
    pub strike_price: f64,
    pub observed_high: f64,
    pub observed_low: f64,
    pub trade_history_contiguous_from_ms: i64,
    pub provenance: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RollingEntryRowV1 {
    pub protocol: String,
    pub feature_protocol: String,
    pub identity: RollingEntryIdentity,
    pub target: TradeReference,
    pub fixed_window_probability: f64,
    pub fixed_context: Vec<f64>,
    pub timeline_features: Vec<f64>,
    pub candle_features: Vec<f64>,
    pub depth: Option<Vec<f64>>,
    pub depth_rejection: Option<String>,
    pub pre_entry_displacement_bps: f64,
    pub pre_entry_range_bps: f64,
    pub distance_from_observed_high_bps: f64,
    pub distance_from_observed_low_bps: f64,
    pub path: PathOutcome,
    pub provenance: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RollingEntryFeaturesV1 {
    pub protocol: String,
    pub feature_protocol: String,
    pub identity: RollingEntryIdentity,
    pub fixed_window_probability: f64,
    pub fixed_context: Vec<f64>,
    pub timeline_features: Vec<f64>,
    pub candle_features: Vec<f64>,
    pub depth: Option<Vec<f64>>,
    pub depth_rejection: Option<String>,
    pub pre_entry_displacement_bps: f64,
    pub pre_entry_range_bps: f64,
    pub distance_from_observed_high_bps: f64,
    pub distance_from_observed_low_bps: f64,
    pub provenance: String,
}

impl RollingEntryRowV1 {
    /// Causal inference projection. Target and path labels are deliberately absent.
    pub fn features(&self) -> RollingEntryFeaturesV1 {
        RollingEntryFeaturesV1 {
            protocol: self.protocol.clone(),
            feature_protocol: self.feature_protocol.clone(),
            identity: self.identity.clone(),
            fixed_window_probability: self.fixed_window_probability,
            fixed_context: self.fixed_context.clone(),
            timeline_features: self.timeline_features.clone(),
            candle_features: self.candle_features.clone(),
            depth: self.depth.clone(),
            depth_rejection: self.depth_rejection.clone(),
            pre_entry_displacement_bps: self.pre_entry_displacement_bps,
            pre_entry_range_bps: self.pre_entry_range_bps,
            distance_from_observed_high_bps: self.distance_from_observed_high_bps,
            distance_from_observed_low_bps: self.distance_from_observed_low_bps,
            provenance: self.provenance.clone(),
        }
    }
}

fn validate_context(context: &FrozenRollingContext) -> Result<()> {
    ensure!(
        context.window_start_ms > 0 && context.window_start_ms % 600_000 == 0,
        "ROLLING_CONTEXT_WINDOW"
    );
    ensure!(
        context.feature_as_of_ms == context.window_start_ms + DECISION_OFFSET_MS,
        "ROLLING_FEATURE_CUTOFF"
    );
    ensure!(
        context.fixed_window_probability.is_finite()
            && (0.0..=1.0).contains(&context.fixed_window_probability),
        "ROLLING_FIXED_PROBABILITY"
    );
    ensure!(
        !context.fixed_context.is_empty() && context.fixed_context.iter().all(|x| x.is_finite()),
        "ROLLING_FIXED_CONTEXT"
    );
    ensure!(
        context.depth.is_some() != context.depth_rejection.is_some(),
        "ROLLING_DEPTH_AVAILABILITY"
    );
    if let Some(depth) = &context.depth {
        ensure!(
            !depth.is_empty() && depth.iter().all(|x| x.is_finite()),
            "ROLLING_DEPTH_FEATURES"
        );
    }
    ensure!(
        [
            context.strike_price,
            context.observed_high,
            context.observed_low
        ]
        .into_iter()
        .all(|x| x.is_finite() && x > 0.0)
            && context.observed_high >= context.observed_low,
        "ROLLING_OBSERVED_PRICES"
    );
    ensure!(!context.provenance.is_empty(), "ROLLING_PROVENANCE");
    let closed_candle_end_ms = context.feature_as_of_ms.div_euclid(CANDLE_MS) * CANDLE_MS;
    ensure!(
        context.trade_history_contiguous_from_ms <= closed_candle_end_ms - REQUIRED_HISTORY_MS,
        "ROLLING_TIMELINE_HISTORY"
    );
    Ok(())
}

fn signed_notional(row: &TradeReference) -> f64 {
    let notional = row.price * row.quantity;
    if row.buyer_is_maker {
        -notional
    } else {
        notional
    }
}

fn summarize_micro(rows: &[&TradeReference]) -> [f64; 7] {
    if rows.is_empty() {
        return [0.0; 7];
    }
    let first = rows[0].price;
    let last = rows[rows.len() - 1].price;
    let high = rows.iter().map(|row| row.price).fold(first, f64::max);
    let low = rows.iter().map(|row| row.price).fold(first, f64::min);
    let quote_volume = rows.iter().map(|row| row.price * row.quantity).sum::<f64>();
    let signed = rows.iter().map(|row| signed_notional(row)).sum::<f64>();
    let path = rows
        .windows(2)
        .map(|pair| (pair[1].price / pair[0].price - 1.0).abs() * 10_000.0)
        .sum::<f64>();
    let displacement = (last / first - 1.0) * 10_000.0;
    [
        (rows.len() as f64).ln_1p(),
        quote_volume.ln_1p(),
        if quote_volume > 0.0 {
            signed / quote_volume
        } else {
            0.0
        },
        displacement,
        (high / low - 1.0) * 10_000.0,
        path,
        if path > 0.0 {
            displacement.abs() / path
        } else {
            0.0
        },
    ]
}

fn timeline_features(trades: &[TradeReference], cutoff_ms: i64) -> Vec<f64> {
    MICRO_HORIZONS_SECONDS
        .into_iter()
        .flat_map(|seconds| {
            let start_ms = cutoff_ms - seconds * 1_000;
            let rows = trades
                .iter()
                .filter(|row| row.event_time_ms >= start_ms && row.event_time_ms <= cutoff_ms)
                .collect::<Vec<_>>();
            summarize_micro(&rows)
        })
        .collect()
}

/// Causal multi-horizon projection shared by historical rows and live evidence.
/// Trades after `cutoff_ms` are ignored by the same frozen formula used by
/// [`build_row`].
pub fn project_timeline_features(trades: &[TradeReference], cutoff_ms: i64) -> Result<Vec<f64>> {
    ensure!(cutoff_ms > 0, "ROLLING_FEATURE_CUTOFF");
    Ok(timeline_features(trades, cutoff_ms))
}

#[derive(Clone, Copy)]
struct Candle {
    open: f64,
    high: f64,
    low: f64,
    close: f64,
    quote_volume: f64,
    signed_notional: f64,
}

impl Candle {
    fn features(self) -> [f64; 7] {
        let range = self.high - self.low;
        let upper = self.high - self.open.max(self.close);
        let lower = self.open.min(self.close) - self.low;
        [
            (self.close / self.open - 1.0) * 10_000.0,
            (self.high / self.low - 1.0) * 10_000.0,
            if range > 0.0 { upper / range } else { 0.0 },
            if range > 0.0 { lower / range } else { 0.0 },
            if range > 0.0 {
                (self.close - self.low) / range
            } else {
                0.5
            },
            self.quote_volume.ln_1p(),
            if self.quote_volume > 0.0 {
                self.signed_notional / self.quote_volume
            } else {
                0.0
            },
        ]
    }
}

fn build_candles(trades: &[TradeReference], cutoff_ms: i64) -> Result<Vec<Candle>> {
    let closed_end_ms = cutoff_ms.div_euclid(CANDLE_MS) * CANDLE_MS;
    let first_start_ms = closed_end_ms - REQUIRED_HISTORY_MS;
    let mut candles = Vec::with_capacity(20);
    for index in 0..20 {
        let start_ms = first_start_ms + index * CANDLE_MS;
        let end_ms = start_ms + CANDLE_MS;
        let rows = trades
            .iter()
            .filter(|row| row.event_time_ms >= start_ms && row.event_time_ms < end_ms)
            .collect::<Vec<_>>();
        ensure!(!rows.is_empty(), "ROLLING_TIMELINE_HISTORY");
        let open = rows[0].price;
        let close = rows[rows.len() - 1].price;
        candles.push(Candle {
            open,
            close,
            high: rows.iter().map(|row| row.price).fold(open, f64::max),
            low: rows.iter().map(|row| row.price).fold(open, f64::min),
            quote_volume: rows.iter().map(|row| row.price * row.quantity).sum(),
            signed_notional: rows.iter().map(|row| signed_notional(row)).sum(),
        });
    }
    Ok(candles)
}

fn candle_features(trades: &[TradeReference], cutoff_ms: i64) -> Result<Vec<f64>> {
    let candles = build_candles(trades, cutoff_ms)?;
    let mut features = candles[candles.len() - CLOSED_CANDLE_LAGS..]
        .iter()
        .rev()
        .flat_map(|candle| candle.features())
        .collect::<Vec<_>>();
    for window in REGIME_CANDLE_WINDOWS {
        let rows = &candles[candles.len() - window..];
        let open = rows[0].open;
        let close = rows[rows.len() - 1].close;
        let high = rows.iter().map(|row| row.high).fold(open, f64::max);
        let low = rows.iter().map(|row| row.low).fold(open, f64::min);
        let returns = rows
            .iter()
            .map(|row| (row.close / row.open - 1.0) * 10_000.0)
            .collect::<Vec<_>>();
        let path = returns.iter().map(|value| value.abs()).sum::<f64>();
        let net = (close / open - 1.0) * 10_000.0;
        let changes = returns
            .windows(2)
            .filter(|pair| pair[0].signum() != pair[1].signum())
            .count();
        let quote_volume = rows.iter().map(|row| row.quote_volume).sum::<f64>();
        let signed = rows.iter().map(|row| row.signed_notional).sum::<f64>();
        features.extend([
            net,
            (high / low - 1.0) * 10_000.0,
            returns
                .iter()
                .map(|value| value * value)
                .sum::<f64>()
                .sqrt(),
            if path > 0.0 { net.abs() / path } else { 0.0 },
            if rows.len() > 1 {
                changes as f64 / (rows.len() - 1) as f64
            } else {
                0.0
            },
            quote_volume.ln_1p(),
            if quote_volume > 0.0 {
                signed / quote_volume
            } else {
                0.0
            },
        ]);
    }
    ensure!(
        features.len() == candle_feature_names().len()
            && features.iter().all(|value| value.is_finite()),
        "ROLLING_CANDLE_FEATURES"
    );
    Ok(features)
}

/// Causal closed-candle projection shared by historical rows and live evidence.
/// The minute containing `cutoff_ms` is deliberately excluded.
pub fn project_candle_features(trades: &[TradeReference], cutoff_ms: i64) -> Result<Vec<f64>> {
    ensure!(cutoff_ms > 0, "ROLLING_FEATURE_CUTOFF");
    candle_features(trades, cutoff_ms)
}

pub fn build_row(
    context: FrozenRollingContext,
    trades: &[TradeReference],
) -> Result<RollingEntryRowV1> {
    validate_context(&context)?;
    let timeline_features = timeline_features(trades, context.feature_as_of_ms);
    let candle_features = candle_features(trades, context.feature_as_of_ms)?;
    let entry = select_reference(trades, context.feature_as_of_ms)?;
    let identity = RollingEntryIdentity::new(context.window_start_ms, entry.clone())?;
    let target = select_reference(trades, identity.target_ms)?;
    let path = trades
        .iter()
        .filter(|row| {
            row.event_time_ms >= entry.event_time_ms
                && (row.event_time_ms < target.event_time_ms
                    || (row.event_time_ms == target.event_time_ms
                        && row.aggregate_trade_id <= target.aggregate_trade_id))
        })
        .cloned()
        .collect::<Vec<_>>();
    let path = path_outcome(&entry, &target, &path)?;
    let bps = |price: f64| (price / context.strike_price - 1.0) * 10_000.0;
    let row = RollingEntryRowV1 {
        protocol: super::contracts::PROTOCOL.into(),
        feature_protocol: FEATURE_PROTOCOL.into(),
        identity,
        target,
        fixed_window_probability: context.fixed_window_probability,
        fixed_context: context.fixed_context,
        timeline_features,
        candle_features,
        depth: context.depth,
        depth_rejection: context.depth_rejection,
        pre_entry_displacement_bps: bps(entry.price),
        pre_entry_range_bps: (context.observed_high / context.observed_low - 1.0) * 10_000.0,
        distance_from_observed_high_bps: (entry.price / context.observed_high - 1.0) * 10_000.0,
        distance_from_observed_low_bps: (entry.price / context.observed_low - 1.0) * 10_000.0,
        path,
        provenance: context.provenance,
    };
    ensure!(
        [
            row.pre_entry_displacement_bps,
            row.pre_entry_range_bps,
            row.distance_from_observed_high_bps,
            row.distance_from_observed_low_bps,
        ]
        .into_iter()
        .all(f64::is_finite),
        "ROLLING_DERIVED_FEATURES"
    );
    Ok(row)
}

pub fn build_rows(mut rows: Vec<RollingEntryRowV1>) -> Result<Vec<RollingEntryRowV1>> {
    rows.sort_by_key(|row| {
        (
            row.identity.window_start_ms,
            row.identity.entry.aggregate_trade_id,
        )
    });
    let mut windows = BTreeSet::new();
    let mut entries = BTreeSet::new();
    for row in &rows {
        ensure!(
            windows.insert(row.identity.window_start_ms)
                && entries.insert(row.identity.entry.aggregate_trade_id),
            "ROLLING_DUPLICATE"
        );
    }
    Ok(rows)
}
