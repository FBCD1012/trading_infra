use anyhow::{ensure, Context};
use serde::{Deserialize, Serialize};

use super::analysis::{BtcOptionsPortraitV1, StrikeLiquidityNodeV1};

pub const BTC_OPTIONS_TEN_MINUTE_SCHEMA_V1: &str = "btc_options_ten_minute_structure.v1";
const MINUTES_PER_YEAR: f64 = 365.0 * 24.0 * 60.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OptionsStructureBiasV1 {
    AboveSpot,
    BelowSpot,
    Balanced,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BtcOptionsTenMinuteStructureV1 {
    pub schema_version: String,
    pub observed_at_ms: i64,
    pub spot: f64,
    pub annualized_atm_iv: f64,
    pub sigma_move_10m: f64,
    pub p50_half_width: f64,
    pub p80_half_width: f64,
    pub p95_half_width: f64,
    pub oi_center_strike: Option<f64>,
    pub gamma_center_strike: Option<f64>,
    pub upper_open_interest_share: Option<f64>,
    pub lower_open_interest_share: Option<f64>,
    pub structure_bias: OptionsStructureBiasV1,
    pub probability_calibrated: bool,
}

pub fn derive_ten_minute_options_structure(
    portrait: &BtcOptionsPortraitV1,
) -> anyhow::Result<BtcOptionsTenMinuteStructureV1> {
    let spot = portrait
        .underlying_price
        .context("missing BTC option underlying price")?;
    let atm_iv = portrait.atm_iv.context("missing BTC option ATM IV")?;
    ensure!(
        spot > 0.0 && spot.is_finite(),
        "invalid BTC option underlying price"
    );
    ensure!(
        atm_iv > 0.0 && atm_iv.is_finite(),
        "invalid BTC option ATM IV"
    );
    let sigma_move_10m = spot * atm_iv * (10.0 / MINUTES_PER_YEAR).sqrt();
    let oi_center_strike = maximum_node(&portrait.strike_liquidity, |node| {
        node.call_open_interest + node.put_open_interest
    });
    let gamma_center_strike =
        maximum_node(&portrait.strike_liquidity, |node| node.gamma_open_interest);
    let upper = sum_oi(&portrait.strike_liquidity, |strike| strike > spot);
    let lower = sum_oi(&portrait.strike_liquidity, |strike| strike < spot);
    let total = upper + lower + sum_oi(&portrait.strike_liquidity, |strike| strike == spot);
    let upper_share = (total > 0.0).then_some(upper / total);
    let lower_share = (total > 0.0).then_some(lower / total);
    let center = oi_center_strike.or(gamma_center_strike);
    let structure_bias = match center {
        Some(value) if value > spot + sigma_move_10m * 0.25 => OptionsStructureBiasV1::AboveSpot,
        Some(value) if value < spot - sigma_move_10m * 0.25 => OptionsStructureBiasV1::BelowSpot,
        _ => OptionsStructureBiasV1::Balanced,
    };
    Ok(BtcOptionsTenMinuteStructureV1 {
        schema_version: BTC_OPTIONS_TEN_MINUTE_SCHEMA_V1.into(),
        observed_at_ms: portrait.observed_at_ms,
        spot,
        annualized_atm_iv: atm_iv,
        sigma_move_10m,
        p50_half_width: sigma_move_10m * 0.67448975,
        p80_half_width: sigma_move_10m * 1.28155157,
        p95_half_width: sigma_move_10m * 1.95996398,
        oi_center_strike,
        gamma_center_strike,
        upper_open_interest_share: upper_share,
        lower_open_interest_share: lower_share,
        structure_bias,
        probability_calibrated: false,
    })
}

fn maximum_node(
    nodes: &[StrikeLiquidityNodeV1],
    value: impl Fn(&StrikeLiquidityNodeV1) -> f64,
) -> Option<f64> {
    nodes
        .iter()
        .filter(|node| value(node) > 0.0)
        .max_by(|left, right| {
            value(left)
                .total_cmp(&value(right))
                .then_with(|| left.strike.total_cmp(&right.strike).reverse())
        })
        .map(|node| node.strike)
}

fn sum_oi(nodes: &[StrikeLiquidityNodeV1], include: impl Fn(f64) -> bool) -> f64 {
    nodes
        .iter()
        .filter(|node| include(node.strike))
        .map(|node| node.call_open_interest + node.put_open_interest)
        .sum()
}
