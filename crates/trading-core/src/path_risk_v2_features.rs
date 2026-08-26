use std::collections::{BTreeMap, BTreeSet};

use anyhow::{Context, ensure};
use serde::{Deserialize, Serialize};

pub const PATH_RISK_V2_HORIZONS_SECS: [u32; 4] = [10, 30, 60, 180];

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct PathRiskV2CloseV1 {
    pub close_time_ms: i64,
    pub close: f64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PathRiskV2PhaseV1 {
    M2,
    M3,
}

impl PathRiskV2PhaseV1 {
    pub const fn elapsed_ms(self) -> i64 {
        match self {
            Self::M2 => 120_000,
            Self::M3 => 180_000,
        }
    }
}

pub fn estimate_m0_remaining_volatility_bps(
    closes: &[PathRiskV2CloseV1],
    anchor_time_ms: i64,
    target_settlement_ms: i64,
) -> anyhow::Result<f64> {
    ensure!(
        anchor_time_ms >= 0 && target_settlement_ms >= anchor_time_ms,
        "Path Risk V2 M0 timing is invalid"
    );
    ensure!(
        closes
            .windows(2)
            .all(|pair| pair[0].close_time_ms < pair[1].close_time_ms),
        "Path Risk V2 M0 closes are not causally ordered"
    );
    let selected = closes
        .iter()
        .filter(|point| {
            point.close_time_ms >= anchor_time_ms - 600_000
                && point.close_time_ms <= anchor_time_ms
                && point.close.is_finite()
                && point.close > 0.0
        })
        .collect::<Vec<_>>();
    ensure!(
        selected.len() >= 2,
        "Path Risk V2 M0 close history is insufficient"
    );
    let variance_sum = selected
        .windows(2)
        .map(|pair| ((pair[1].close / pair[0].close).ln() * 10_000.0).powi(2))
        .sum::<f64>();
    let coverage_ms = (selected.last().expect("selected close").close_time_ms
        - selected.first().expect("selected close").close_time_ms)
        .max(60_000);
    let remaining_ms = target_settlement_ms - anchor_time_ms;
    Ok((variance_sum.sqrt() * (remaining_ms as f64 / coverage_ms as f64).sqrt()).max(0.01))
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct PathRiskV2TradeV1 {
    pub aggregate_trade_id: u64,
    pub timestamp_ms: i64,
    pub price: f64,
    pub quantity: f64,
    pub aggressive_buy: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PathRiskV2VariationV1 {
    pub realized_variance: f64,
    pub positive_semivariance: f64,
    pub negative_semivariance: f64,
    pub bipower_variation: f64,
    pub jump_variation: f64,
    pub jump_ratio: f64,
    pub realized_quarticity: f64,
    pub trade_count: usize,
    pub aggressive_trade_imbalance: f64,
    pub high_low_range_bps: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PathRiskV2ObservationFeaturesV1 {
    pub schema_version: String,
    pub observation_time_ms: i64,
    pub current_price: f64,
    pub price_change_bps: BTreeMap<u32, f64>,
    pub variation_by_horizon_secs: BTreeMap<u32, Option<PathRiskV2VariationV1>>,
    pub volatility_of_volatility: f64,
    pub trade_arrival_intensity_180s: f64,
    pub aggressive_trade_imbalance_180s: f64,
    pub high_low_range_180s_bps: f64,
    pub source_first_trade_id: u64,
    pub source_last_trade_id: u64,
    pub source_trade_count: usize,
    pub source_coverage_start_ms: i64,
    pub source_coverage_end_ms: i64,
    pub actionable: bool,
}

pub fn build_path_risk_v2_observation_features(
    trades: &[PathRiskV2TradeV1],
    scheduled_observation_ms: i64,
    max_observation_age_ms: i64,
) -> anyhow::Result<PathRiskV2ObservationFeaturesV1> {
    ensure!(!trades.is_empty(), "Path Risk V2 trade history is empty");
    ensure!(
        scheduled_observation_ms >= 0 && max_observation_age_ms >= 0,
        "Path Risk V2 observation timing is invalid"
    );
    ensure!(
        trades.iter().all(|trade| {
            trade.timestamp_ms >= 0
                && trade.price.is_finite()
                && trade.price > 0.0
                && trade.quantity.is_finite()
                && trade.quantity > 0.0
        }),
        "Path Risk V2 trades contain invalid values"
    );
    ensure!(
        trades.windows(2).all(|pair| {
            (pair[0].timestamp_ms, pair[0].aggregate_trade_id)
                < (pair[1].timestamp_ms, pair[1].aggregate_trade_id)
        }),
        "Path Risk V2 trades are not causally ordered"
    );
    let unique_ids = trades
        .iter()
        .map(|trade| trade.aggregate_trade_id)
        .collect::<BTreeSet<_>>();
    ensure!(
        unique_ids.len() == trades.len(),
        "Path Risk V2 trades contain duplicate aggregate IDs"
    );
    let observation = trades
        .iter()
        .rev()
        .find(|trade| trade.timestamp_ms <= scheduled_observation_ms)
        .context("Path Risk V2 causal observation trade is missing")?;
    ensure!(
        scheduled_observation_ms - observation.timestamp_ms <= max_observation_age_ms,
        "Path Risk V2 observation trade is stale"
    );
    let history_start_ms = observation.timestamp_ms - 180_000;
    let selected = trades
        .iter()
        .filter(|trade| {
            history_start_ms <= trade.timestamp_ms && trade.timestamp_ms <= observation.timestamp_ms
        })
        .collect::<Vec<_>>();
    ensure!(
        trades
            .iter()
            .any(|trade| trade.timestamp_ms <= history_start_ms),
        "Path Risk V2 trade history does not cover 180 seconds"
    );
    ensure!(
        selected.len() >= 2,
        "Path Risk V2 180-second history has insufficient trades"
    );
    ensure!(
        selected.windows(2).all(|pair| {
            pair[0].aggregate_trade_id.checked_add(1) == Some(pair[1].aggregate_trade_id)
        }),
        "Path Risk V2 aggregate trade gap detected"
    );

    let mut price_change_bps = BTreeMap::new();
    let mut variation_by_horizon_secs = BTreeMap::new();
    let mut scaled_volatilities = Vec::new();
    for horizon in PATH_RISK_V2_HORIZONS_SECS {
        let start_ms = observation.timestamp_ms - i64::from(horizon) * 1_000;
        let horizon_trades = selected
            .iter()
            .copied()
            .filter(|trade| trade.timestamp_ms >= start_ms)
            .collect::<Vec<_>>();
        let base = horizon_trades
            .first()
            .context("Path Risk V2 horizon base trade is missing")?;
        price_change_bps.insert(horizon, (observation.price / base.price - 1.0) * 10_000.0);
        let variation = variation_from_trades(&horizon_trades);
        if let Some(value) = &variation {
            scaled_volatilities
                .push(value.realized_variance.sqrt() * (180.0 / f64::from(horizon)).sqrt());
        }
        variation_by_horizon_secs.insert(horizon, variation);
    }
    let long = variation_by_horizon_secs
        .get(&180)
        .and_then(Option::as_ref)
        .context("Path Risk V2 180-second variation is unavailable")?;
    let mean_volatility =
        scaled_volatilities.iter().sum::<f64>() / scaled_volatilities.len() as f64;
    let volatility_of_volatility = (scaled_volatilities
        .iter()
        .map(|value| (value - mean_volatility).powi(2))
        .sum::<f64>()
        / scaled_volatilities.len() as f64)
        .sqrt();
    let trade_arrival_intensity_180s = long.trade_count as f64 / 180.0;
    let aggressive_trade_imbalance_180s = long.aggressive_trade_imbalance;
    let high_low_range_180s_bps = long.high_low_range_bps;

    Ok(PathRiskV2ObservationFeaturesV1 {
        schema_version: "path_risk_v2_observation_features.v1".to_string(),
        observation_time_ms: observation.timestamp_ms,
        current_price: observation.price,
        price_change_bps,
        variation_by_horizon_secs,
        volatility_of_volatility,
        trade_arrival_intensity_180s,
        aggressive_trade_imbalance_180s,
        high_low_range_180s_bps,
        source_first_trade_id: selected
            .first()
            .expect("selected trades")
            .aggregate_trade_id,
        source_last_trade_id: selected.last().expect("selected trades").aggregate_trade_id,
        source_trade_count: selected.len(),
        source_coverage_start_ms: selected.first().expect("selected trades").timestamp_ms,
        source_coverage_end_ms: selected.last().expect("selected trades").timestamp_ms,
        actionable: false,
    })
}

pub fn realized_variation_from_log_returns(
    log_returns: &[f64],
) -> anyhow::Result<(f64, f64, f64, f64, f64, f64, f64)> {
    ensure!(
        !log_returns.is_empty(),
        "realized variation requires at least one return"
    );
    ensure!(
        log_returns.iter().all(|value| value.is_finite()),
        "realized variation returns must be finite"
    );
    let realized_variance = log_returns.iter().map(|value| value * value).sum::<f64>();
    let positive_semivariance = log_returns
        .iter()
        .filter(|value| **value > 0.0)
        .map(|value| value * value)
        .sum::<f64>();
    let negative_semivariance = log_returns
        .iter()
        .filter(|value| **value <= 0.0)
        .map(|value| value * value)
        .sum::<f64>();
    let bipower_variation = std::f64::consts::FRAC_PI_2
        * log_returns
            .windows(2)
            .map(|pair| pair[0].abs() * pair[1].abs())
            .sum::<f64>();
    let jump_variation = (realized_variance - bipower_variation).max(0.0);
    let jump_ratio = if realized_variance > 0.0 {
        jump_variation / realized_variance
    } else {
        0.0
    };
    let realized_quarticity =
        log_returns.len() as f64 / 3.0 * log_returns.iter().map(|value| value.powi(4)).sum::<f64>();
    Ok((
        realized_variance,
        positive_semivariance,
        negative_semivariance,
        bipower_variation,
        jump_variation,
        jump_ratio,
        realized_quarticity,
    ))
}

fn variation_from_trades(trades: &[&PathRiskV2TradeV1]) -> Option<PathRiskV2VariationV1> {
    if trades.len() < 2 {
        return None;
    }
    let log_returns = trades
        .windows(2)
        .map(|pair| (pair[1].price / pair[0].price).ln())
        .collect::<Vec<_>>();
    let (
        realized_variance,
        positive_semivariance,
        negative_semivariance,
        bipower_variation,
        jump_variation,
        jump_ratio,
        realized_quarticity,
    ) = realized_variation_from_log_returns(&log_returns).ok()?;
    let buy_quote = trades
        .iter()
        .filter(|trade| trade.aggressive_buy)
        .map(|trade| trade.price * trade.quantity)
        .sum::<f64>();
    let sell_quote = trades
        .iter()
        .filter(|trade| !trade.aggressive_buy)
        .map(|trade| trade.price * trade.quantity)
        .sum::<f64>();
    let quote_total = buy_quote + sell_quote;
    let high = trades
        .iter()
        .map(|trade| trade.price)
        .fold(f64::NEG_INFINITY, f64::max);
    let low = trades
        .iter()
        .map(|trade| trade.price)
        .fold(f64::INFINITY, f64::min);
    Some(PathRiskV2VariationV1 {
        realized_variance,
        positive_semivariance,
        negative_semivariance,
        bipower_variation,
        jump_variation,
        jump_ratio,
        realized_quarticity,
        trade_count: trades.len(),
        aggressive_trade_imbalance: if quote_total > 0.0 {
            (buy_quote - sell_quote) / quote_total
        } else {
            0.0
        },
        high_low_range_bps: (high / low - 1.0) * 10_000.0,
    })
}
