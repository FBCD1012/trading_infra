use std::collections::BTreeMap;

use anyhow::{Context, ensure};
use serde::{Deserialize, Serialize};

use crate::ten_minute_context::TenMinutePricingContextV1;

pub const M0_INTERNAL_FEATURE_NAMES: [&str; 42] = [
    "distance_to_strike_bps",
    "z_to_strike",
    "remaining_volatility_bps",
    "return_60s_bps",
    "return_180s_bps",
    "return_300s_bps",
    "return_600s_bps",
    "realized_volatility_60s_bps",
    "realized_volatility_180s_bps",
    "realized_volatility_600s_bps",
    "upside_semivariance_bps2",
    "downside_semivariance_bps2",
    "jump_score",
    "spot_perp_lead_bps",
    "basis_change_bps",
    "oi_change_bps",
    "oi_acceleration_bps",
    "spread_bps",
    "orderbook_age_ms",
    "microprice_offset_bps",
    "depth_imbalance_l1",
    "depth_imbalance_l5",
    "depth_imbalance_l10",
    "mlofi_l5",
    "cancel_execute_imbalance",
    "flow_imbalance_10s",
    "flow_imbalance_30s",
    "flow_imbalance_60s",
    "flow_imbalance_180s",
    "flow_imbalance_300s",
    "flow_imbalance_600s",
    "impact_efficiency_10s",
    "impact_efficiency_60s",
    "impact_efficiency_600s",
    "flow_decay_score",
    "absorption_score",
    "refill_score",
    "liquidation_impulse_usdt",
    "flow_state",
    "cvd_trend",
    "depth_pressure",
    "max_latency_ms",
];

pub const M0_POLY_FEATURE_NAMES: [&str; 7] = [
    "market_up_probability",
    "probability_change_10s",
    "probability_change_30s",
    "spread",
    "quote_age_ms",
    "window_start_alignment_ms",
    "settlement_alignment_ms",
];

pub const M0_LEAD5M_FEATURE_NAMES: [&str; 5] = [
    "active_leg_up_probability",
    "probability_change_10s",
    "probability_change_30s",
    "spread",
    "quote_age_ms",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum M0InternalFeature {
    DistanceToStrikeBps,
    ZToStrike,
    RemainingVolatilityBps,
    Return60sBps,
    Return180sBps,
    Return300sBps,
    Return600sBps,
    RealizedVolatility60sBps,
    RealizedVolatility180sBps,
    RealizedVolatility600sBps,
    UpsideSemivarianceBps2,
    DownsideSemivarianceBps2,
    JumpScore,
    SpotPerpLeadBps,
    BasisChangeBps,
    OiChangeBps,
    OiAccelerationBps,
    SpreadBps,
    OrderbookAgeMs,
    MicropriceOffsetBps,
    DepthImbalanceL1,
    DepthImbalanceL5,
    DepthImbalanceL10,
    MlofiL5,
    CancelExecuteImbalance,
    FlowImbalance10s,
    FlowImbalance30s,
    FlowImbalance60s,
    FlowImbalance180s,
    FlowImbalance300s,
    FlowImbalance600s,
    ImpactEfficiency10s,
    ImpactEfficiency60s,
    ImpactEfficiency600s,
    FlowDecayScore,
    AbsorptionScore,
    RefillScore,
    LiquidationImpulseUsdt,
    FlowState,
    CvdTrend,
    DepthPressure,
    MaxLatencyMs,
}

impl M0InternalFeature {
    pub const ALL: [Self; 42] = [
        Self::DistanceToStrikeBps,
        Self::ZToStrike,
        Self::RemainingVolatilityBps,
        Self::Return60sBps,
        Self::Return180sBps,
        Self::Return300sBps,
        Self::Return600sBps,
        Self::RealizedVolatility60sBps,
        Self::RealizedVolatility180sBps,
        Self::RealizedVolatility600sBps,
        Self::UpsideSemivarianceBps2,
        Self::DownsideSemivarianceBps2,
        Self::JumpScore,
        Self::SpotPerpLeadBps,
        Self::BasisChangeBps,
        Self::OiChangeBps,
        Self::OiAccelerationBps,
        Self::SpreadBps,
        Self::OrderbookAgeMs,
        Self::MicropriceOffsetBps,
        Self::DepthImbalanceL1,
        Self::DepthImbalanceL5,
        Self::DepthImbalanceL10,
        Self::MlofiL5,
        Self::CancelExecuteImbalance,
        Self::FlowImbalance10s,
        Self::FlowImbalance30s,
        Self::FlowImbalance60s,
        Self::FlowImbalance180s,
        Self::FlowImbalance300s,
        Self::FlowImbalance600s,
        Self::ImpactEfficiency10s,
        Self::ImpactEfficiency60s,
        Self::ImpactEfficiency600s,
        Self::FlowDecayScore,
        Self::AbsorptionScore,
        Self::RefillScore,
        Self::LiquidationImpulseUsdt,
        Self::FlowState,
        Self::CvdTrend,
        Self::DepthPressure,
        Self::MaxLatencyMs,
    ];

    pub fn name(self) -> &'static str {
        M0_INTERNAL_FEATURE_NAMES[self as usize]
    }

    pub fn is_categorical(self) -> bool {
        matches!(self, Self::FlowState | Self::CvdTrend | Self::DepthPressure)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum M0FeatureValue {
    Numeric(f64),
    Category(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum M0PolyFeature {
    MarketUpProbability,
    ProbabilityChange10s,
    ProbabilityChange30s,
    Spread,
    QuoteAgeMs,
    WindowStartAlignmentMs,
    SettlementAlignmentMs,
}

impl M0PolyFeature {
    pub const ALL: [Self; 7] = [
        Self::MarketUpProbability,
        Self::ProbabilityChange10s,
        Self::ProbabilityChange30s,
        Self::Spread,
        Self::QuoteAgeMs,
        Self::WindowStartAlignmentMs,
        Self::SettlementAlignmentMs,
    ];

    pub fn name(self) -> &'static str {
        M0_POLY_FEATURE_NAMES[self as usize]
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum M0Lead5mFeature {
    ActiveLegUpProbability,
    ProbabilityChange10s,
    ProbabilityChange30s,
    Spread,
    QuoteAgeMs,
}

impl M0Lead5mFeature {
    pub const ALL: [Self; 5] = [
        Self::ActiveLegUpProbability,
        Self::ProbabilityChange10s,
        Self::ProbabilityChange30s,
        Self::Spread,
        Self::QuoteAgeMs,
    ];

    pub fn name(self) -> &'static str {
        M0_LEAD5M_FEATURE_NAMES[self as usize]
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct M0InternalInput {
    pub generated_at_ms: i64,
    pub values: BTreeMap<M0InternalFeature, M0FeatureValue>,
}

impl M0InternalInput {
    pub fn numeric(&self, feature: M0InternalFeature) -> Option<f64> {
        match self.values.get(&feature) {
            Some(M0FeatureValue::Numeric(value)) => Some(*value),
            _ => None,
        }
    }

    pub fn category(&self, feature: M0InternalFeature) -> Option<&str> {
        match self.values.get(&feature) {
            Some(M0FeatureValue::Category(value)) => Some(value),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct M0PolyInput {
    pub internal: M0InternalInput,
    pub market_up_probability: f64,
    pub probability_change_10s: Option<f64>,
    pub probability_change_30s: Option<f64>,
    pub spread: Option<f64>,
    pub quote_age_ms: i64,
    pub window_start_alignment_ms: i64,
    pub settlement_alignment_ms: i64,
}

impl M0PolyInput {
    pub fn numeric(&self, feature: M0PolyFeature) -> Option<f64> {
        match feature {
            M0PolyFeature::MarketUpProbability => Some(self.market_up_probability),
            M0PolyFeature::ProbabilityChange10s => self.probability_change_10s,
            M0PolyFeature::ProbabilityChange30s => self.probability_change_30s,
            M0PolyFeature::Spread => self.spread,
            M0PolyFeature::QuoteAgeMs => Some(self.quote_age_ms as f64),
            M0PolyFeature::WindowStartAlignmentMs => Some(self.window_start_alignment_ms as f64),
            M0PolyFeature::SettlementAlignmentMs => Some(self.settlement_alignment_ms as f64),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct M0Lead5mInput {
    pub internal: M0InternalInput,
    pub active_leg_up_probability: f64,
    pub probability_change_10s: Option<f64>,
    pub probability_change_30s: Option<f64>,
    pub spread: f64,
    pub quote_age_ms: i64,
    pub max_quote_age_ms: i64,
}

impl M0Lead5mInput {
    pub fn validate(&self) -> anyhow::Result<()> {
        ensure!(
            self.active_leg_up_probability.is_finite()
                && (0.0..=1.0).contains(&self.active_leg_up_probability),
            "Lead5m active-leg probability is invalid"
        );
        ensure!(
            self.spread.is_finite() && self.spread >= 0.0,
            "Lead5m spread is invalid"
        );
        ensure!(
            self.quote_age_ms >= 0
                && self.max_quote_age_ms >= 0
                && self.quote_age_ms <= self.max_quote_age_ms,
            "Lead5m quote is stale or has invalid age"
        );
        ensure!(
            self.probability_change_10s
                .is_none_or(|value| value.is_finite())
                && self
                    .probability_change_30s
                    .is_none_or(|value| value.is_finite()),
            "Lead5m probability change is invalid"
        );
        Ok(())
    }

    pub fn numeric(&self, feature: M0Lead5mFeature) -> Option<f64> {
        match feature {
            M0Lead5mFeature::ActiveLegUpProbability => Some(self.active_leg_up_probability),
            M0Lead5mFeature::ProbabilityChange10s => self.probability_change_10s,
            M0Lead5mFeature::ProbabilityChange30s => self.probability_change_30s,
            M0Lead5mFeature::Spread => Some(self.spread),
            M0Lead5mFeature::QuoteAgeMs => Some(self.quote_age_ms as f64),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum PolyEligibility {
    Available(M0PolyInput),
    Unavailable { blockers: Vec<String> },
}

pub fn build_m0_internal_input(
    context: &TenMinutePricingContextV1,
) -> anyhow::Result<M0InternalInput> {
    ensure!(
        context.schema_version == "ten_minute_pricing_context.v1",
        "unsupported M0 context schema"
    );
    let elapsed_ms = context
        .generated_at_ms
        .saturating_sub(context.base.window_start_ms);
    ensure!(
        (0..60_000).contains(&elapsed_ms),
        "context is not an M0 observation"
    );
    ensure!(
        context.base.ready
            && context.order_book.ready
            && context.order_book.execution_grade
            && context.base.generated_at_ms == context.generated_at_ms
            && context.order_book.generated_at_ms == context.generated_at_ms,
        "order_book_not_ready"
    );

    let base = &context.base;
    let book = &context.order_book;
    let mut values = BTreeMap::new();
    insert_numeric(
        &mut values,
        M0InternalFeature::DistanceToStrikeBps,
        base.distance_to_strike_bps,
    );
    insert_numeric(&mut values, M0InternalFeature::ZToStrike, base.z_to_strike);
    insert_numeric(
        &mut values,
        M0InternalFeature::RemainingVolatilityBps,
        base.remaining_volatility_bps,
    );
    insert_numeric(
        &mut values,
        M0InternalFeature::Return60sBps,
        base.return_60s_bps,
    );
    insert_numeric(
        &mut values,
        M0InternalFeature::Return180sBps,
        base.return_180s_bps,
    );
    insert_numeric(
        &mut values,
        M0InternalFeature::Return300sBps,
        base.return_300s_bps,
    );
    insert_numeric(
        &mut values,
        M0InternalFeature::Return600sBps,
        base.return_600s_bps,
    );
    insert_numeric(
        &mut values,
        M0InternalFeature::RealizedVolatility60sBps,
        base.realized_volatility_60s_bps,
    );
    insert_numeric(
        &mut values,
        M0InternalFeature::RealizedVolatility180sBps,
        base.realized_volatility_180s_bps,
    );
    insert_numeric(
        &mut values,
        M0InternalFeature::RealizedVolatility600sBps,
        base.realized_volatility_600s_bps,
    );
    insert_numeric(
        &mut values,
        M0InternalFeature::UpsideSemivarianceBps2,
        base.upside_semivariance_bps2,
    );
    insert_numeric(
        &mut values,
        M0InternalFeature::DownsideSemivarianceBps2,
        base.downside_semivariance_bps2,
    );
    insert_numeric(&mut values, M0InternalFeature::JumpScore, base.jump_score);
    insert_numeric(
        &mut values,
        M0InternalFeature::SpotPerpLeadBps,
        base.spot_perp_lead_bps,
    );
    insert_numeric(
        &mut values,
        M0InternalFeature::BasisChangeBps,
        base.basis_change_bps,
    );
    insert_numeric(
        &mut values,
        M0InternalFeature::OiChangeBps,
        base.oi_change_bps,
    );
    insert_numeric(
        &mut values,
        M0InternalFeature::OiAccelerationBps,
        base.oi_acceleration_bps,
    );
    insert_numeric(&mut values, M0InternalFeature::SpreadBps, book.spread_bps);
    insert_i64(
        &mut values,
        M0InternalFeature::OrderbookAgeMs,
        book.orderbook_age_ms,
    );
    insert_numeric(
        &mut values,
        M0InternalFeature::MicropriceOffsetBps,
        book.microprice_offset_bps,
    );
    insert_numeric(
        &mut values,
        M0InternalFeature::DepthImbalanceL1,
        book.depth_imbalance_l1,
    );
    insert_numeric(
        &mut values,
        M0InternalFeature::DepthImbalanceL5,
        book.depth_imbalance_l5,
    );
    insert_numeric(
        &mut values,
        M0InternalFeature::DepthImbalanceL10,
        book.depth_imbalance_l10,
    );
    insert_numeric(&mut values, M0InternalFeature::MlofiL5, book.mlofi_l5);
    insert_numeric(
        &mut values,
        M0InternalFeature::CancelExecuteImbalance,
        book.cancel_execute_imbalance,
    );
    insert_numeric(
        &mut values,
        M0InternalFeature::FlowImbalance10s,
        book.flow_imbalance_10s,
    );
    insert_numeric(
        &mut values,
        M0InternalFeature::FlowImbalance30s,
        book.flow_imbalance_30s,
    );
    insert_numeric(
        &mut values,
        M0InternalFeature::FlowImbalance60s,
        book.flow_imbalance_60s,
    );
    insert_numeric(
        &mut values,
        M0InternalFeature::FlowImbalance180s,
        book.flow_imbalance_180s,
    );
    insert_numeric(
        &mut values,
        M0InternalFeature::FlowImbalance300s,
        book.flow_imbalance_300s,
    );
    insert_numeric(
        &mut values,
        M0InternalFeature::FlowImbalance600s,
        book.flow_imbalance_600s,
    );
    insert_numeric(
        &mut values,
        M0InternalFeature::ImpactEfficiency10s,
        book.impact_efficiency_10s,
    );
    insert_numeric(
        &mut values,
        M0InternalFeature::ImpactEfficiency60s,
        book.impact_efficiency_60s,
    );
    insert_numeric(
        &mut values,
        M0InternalFeature::ImpactEfficiency600s,
        book.impact_efficiency_600s,
    );
    insert_numeric(
        &mut values,
        M0InternalFeature::FlowDecayScore,
        book.flow_decay_score,
    );
    insert_numeric(
        &mut values,
        M0InternalFeature::AbsorptionScore,
        book.absorption_score,
    );
    insert_numeric(
        &mut values,
        M0InternalFeature::RefillScore,
        book.refill_score,
    );
    insert_numeric(
        &mut values,
        M0InternalFeature::LiquidationImpulseUsdt,
        book.liquidation_impulse_usdt,
    );
    insert_category(
        &mut values,
        M0InternalFeature::FlowState,
        book.flow_state.as_ref(),
    )?;
    insert_category(
        &mut values,
        M0InternalFeature::CvdTrend,
        book.cvd_trend.as_ref(),
    )?;
    insert_category(
        &mut values,
        M0InternalFeature::DepthPressure,
        book.depth_pressure.as_ref(),
    )?;
    insert_i64(
        &mut values,
        M0InternalFeature::MaxLatencyMs,
        book.max_latency_ms,
    );

    Ok(M0InternalInput {
        generated_at_ms: context.generated_at_ms,
        values,
    })
}

pub fn build_m0_poly_input(
    context: &TenMinutePricingContextV1,
    max_quote_age_ms: i64,
) -> anyhow::Result<PolyEligibility> {
    ensure!(
        max_quote_age_ms > 0,
        "Poly quote maximum age must be positive"
    );
    let internal = match build_m0_internal_input(context) {
        Ok(input) => input,
        Err(_) => {
            return Ok(PolyEligibility::Unavailable {
                blockers: vec!["internal_input_unavailable".to_string()],
            });
        }
    };
    let market = &context.cross_market;
    let mut blockers = Vec::new();
    if !market.ready || market.generated_at_ms != context.generated_at_ms {
        blockers.push("poly_context_not_ready".to_string());
    }
    let market_up_probability = market
        .market_up_probability
        .filter(|value| value.is_finite() && (0.0..=1.0).contains(value));
    if market_up_probability.is_none() {
        blockers.push("poly_probability_unavailable".to_string());
    }
    let quote_age_ms = market.quote_age_ms.filter(|age| *age >= 0);
    match quote_age_ms {
        Some(age) if age > max_quote_age_ms => blockers.push("poly_quote_stale".to_string()),
        None => blockers.push("poly_quote_age_unavailable".to_string()),
        _ => {}
    }
    let contract_aligned = market.source_contract_horizon_secs == Some(600)
        && market.source_contract_start_time_ms == Some(context.base.window_start_ms)
        && market.source_contract_end_time_ms == Some(context.base.target_settlement_ms)
        && market.window_start_alignment_ms == Some(0)
        && market.settlement_alignment_ms == Some(0);
    if !contract_aligned {
        blockers.push("poly_contract_misaligned".to_string());
    }
    let probability_change_10s = finite(market.probability_change_10s);
    let probability_change_30s = finite(market.probability_change_30s);
    let spread = market
        .spread
        .filter(|value| value.is_finite() && *value >= 0.0 && *value <= 1.0);
    if market.spread.is_some() && spread.is_none() {
        blockers.push("poly_spread_invalid".to_string());
    }
    blockers.sort();
    blockers.dedup();
    if !blockers.is_empty() {
        return Ok(PolyEligibility::Unavailable { blockers });
    }

    Ok(PolyEligibility::Available(M0PolyInput {
        internal,
        market_up_probability: market_up_probability.expect("validated probability"),
        probability_change_10s,
        probability_change_30s,
        spread,
        quote_age_ms: quote_age_ms.expect("validated quote age"),
        window_start_alignment_ms: market
            .window_start_alignment_ms
            .expect("validated window alignment"),
        settlement_alignment_ms: market
            .settlement_alignment_ms
            .expect("validated settlement alignment"),
    }))
}

fn insert_numeric(
    values: &mut BTreeMap<M0InternalFeature, M0FeatureValue>,
    feature: M0InternalFeature,
    value: Option<f64>,
) {
    if let Some(value) = finite(value) {
        values.insert(feature, M0FeatureValue::Numeric(value));
    }
}

fn insert_i64(
    values: &mut BTreeMap<M0InternalFeature, M0FeatureValue>,
    feature: M0InternalFeature,
    value: Option<i64>,
) {
    if let Some(value) = value {
        values.insert(feature, M0FeatureValue::Numeric(value as f64));
    }
}

fn insert_category<T: Serialize>(
    values: &mut BTreeMap<M0InternalFeature, M0FeatureValue>,
    feature: M0InternalFeature,
    value: Option<&T>,
) -> anyhow::Result<()> {
    let Some(value) = value else {
        return Ok(());
    };
    let category = serde_json::to_value(value)
        .context("failed to serialize M0 categorical feature")?
        .as_str()
        .map(str::to_string)
        .context("M0 categorical feature did not serialize as a string")?;
    values.insert(feature, M0FeatureValue::Category(category));
    Ok(())
}

fn finite(value: Option<f64>) -> Option<f64> {
    value.filter(|value| value.is_finite())
}
