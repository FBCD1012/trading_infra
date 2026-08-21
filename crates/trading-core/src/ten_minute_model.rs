use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::ten_minute_context::TenMinutePricingContextV1;

pub const BINANCE_FEATURE_ALLOWLIST: [&str; 24] = [
    "sample_minute",
    "z_to_strike",
    "remaining_volatility_bps",
    "return_60s_bps",
    "return_180s_bps",
    "return_600s_bps",
    "jump_score",
    "spot_perp_lead_bps",
    "basis_change_bps",
    "oi_change_bps",
    "oi_acceleration_bps",
    "microprice_offset_bps",
    "depth_imbalance_l5",
    "mlofi_l5",
    "cancel_execute_imbalance",
    "flow_imbalance_60s",
    "flow_imbalance_600s",
    "flow_decay_score",
    "absorption_score",
    "refill_score",
    "liquidation_impulse_usdt",
    "flow_state",
    "cvd_trend",
    "depth_pressure",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TenMinuteModelFeature {
    SampleMinute,
    ZToStrike,
    RemainingVolatilityBps,
    Return60sBps,
    Return180sBps,
    Return600sBps,
    JumpScore,
    SpotPerpLeadBps,
    BasisChangeBps,
    OiChangeBps,
    OiAccelerationBps,
    MicropriceOffsetBps,
    DepthImbalanceL5,
    MlofiL5,
    CancelExecuteImbalance,
    FlowImbalance60s,
    FlowImbalance600s,
    FlowDecayScore,
    AbsorptionScore,
    RefillScore,
    LiquidationImpulseUsdt,
    FlowState,
    CvdTrend,
    DepthPressure,
    MarketCalibratedUpProbability,
    MarketProbabilityChange30s,
    MarketSpread,
}

impl TenMinuteModelFeature {
    pub const ALL: [Self; 27] = [
        Self::SampleMinute,
        Self::ZToStrike,
        Self::RemainingVolatilityBps,
        Self::Return60sBps,
        Self::Return180sBps,
        Self::Return600sBps,
        Self::JumpScore,
        Self::SpotPerpLeadBps,
        Self::BasisChangeBps,
        Self::OiChangeBps,
        Self::OiAccelerationBps,
        Self::MicropriceOffsetBps,
        Self::DepthImbalanceL5,
        Self::MlofiL5,
        Self::CancelExecuteImbalance,
        Self::FlowImbalance60s,
        Self::FlowImbalance600s,
        Self::FlowDecayScore,
        Self::AbsorptionScore,
        Self::RefillScore,
        Self::LiquidationImpulseUsdt,
        Self::FlowState,
        Self::CvdTrend,
        Self::DepthPressure,
        Self::MarketCalibratedUpProbability,
        Self::MarketProbabilityChange30s,
        Self::MarketSpread,
    ];

    pub fn is_categorical(self) -> bool {
        matches!(
            self,
            Self::SampleMinute | Self::FlowState | Self::CvdTrend | Self::DepthPressure
        )
    }

    pub const fn is_binance_only(self) -> bool {
        !matches!(
            self,
            Self::MarketCalibratedUpProbability
                | Self::MarketProbabilityChange30s
                | Self::MarketSpread
        )
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum TenMinuteModelValue {
    Numeric(f64),
    Category(String),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TenMinuteModelInput {
    pub generated_at_ms: i64,
    pub values: BTreeMap<TenMinuteModelFeature, TenMinuteModelValue>,
}

pub fn build_ten_minute_model_input(context: &TenMinutePricingContextV1) -> TenMinuteModelInput {
    let mut values = BTreeMap::new();
    let sample_minute = context
        .generated_at_ms
        .saturating_sub(context.base.window_start_ms)
        .div_euclid(60_000)
        .clamp(0, 9);
    values.insert(
        TenMinuteModelFeature::SampleMinute,
        TenMinuteModelValue::Category(format!("M{sample_minute}")),
    );
    let base = &context.base;
    insert_numeric(
        &mut values,
        TenMinuteModelFeature::ZToStrike,
        base.z_to_strike,
    );
    insert_numeric(
        &mut values,
        TenMinuteModelFeature::RemainingVolatilityBps,
        base.remaining_volatility_bps,
    );
    insert_numeric(
        &mut values,
        TenMinuteModelFeature::Return60sBps,
        base.return_60s_bps,
    );
    insert_numeric(
        &mut values,
        TenMinuteModelFeature::Return180sBps,
        base.return_180s_bps,
    );
    insert_numeric(
        &mut values,
        TenMinuteModelFeature::Return600sBps,
        base.return_600s_bps,
    );
    insert_numeric(
        &mut values,
        TenMinuteModelFeature::JumpScore,
        base.jump_score,
    );
    insert_numeric(
        &mut values,
        TenMinuteModelFeature::SpotPerpLeadBps,
        base.spot_perp_lead_bps,
    );
    insert_numeric(
        &mut values,
        TenMinuteModelFeature::BasisChangeBps,
        base.basis_change_bps,
    );
    insert_numeric(
        &mut values,
        TenMinuteModelFeature::OiChangeBps,
        base.oi_change_bps,
    );
    insert_numeric(
        &mut values,
        TenMinuteModelFeature::OiAccelerationBps,
        base.oi_acceleration_bps,
    );

    if context.order_book.ready {
        let book = &context.order_book;
        insert_numeric(
            &mut values,
            TenMinuteModelFeature::MicropriceOffsetBps,
            book.microprice_offset_bps,
        );
        insert_numeric(
            &mut values,
            TenMinuteModelFeature::DepthImbalanceL5,
            book.depth_imbalance_l5,
        );
        insert_numeric(&mut values, TenMinuteModelFeature::MlofiL5, book.mlofi_l5);
        insert_numeric(
            &mut values,
            TenMinuteModelFeature::CancelExecuteImbalance,
            book.cancel_execute_imbalance,
        );
        insert_numeric(
            &mut values,
            TenMinuteModelFeature::FlowImbalance60s,
            book.flow_imbalance_60s,
        );
        insert_numeric(
            &mut values,
            TenMinuteModelFeature::FlowImbalance600s,
            book.flow_imbalance_600s,
        );
        insert_numeric(
            &mut values,
            TenMinuteModelFeature::FlowDecayScore,
            book.flow_decay_score,
        );
        insert_numeric(
            &mut values,
            TenMinuteModelFeature::AbsorptionScore,
            book.absorption_score,
        );
        insert_numeric(
            &mut values,
            TenMinuteModelFeature::RefillScore,
            book.refill_score,
        );
        insert_numeric(
            &mut values,
            TenMinuteModelFeature::LiquidationImpulseUsdt,
            book.liquidation_impulse_usdt,
        );
        insert_category(
            &mut values,
            TenMinuteModelFeature::FlowState,
            book.flow_state.as_ref(),
        );
        insert_category(
            &mut values,
            TenMinuteModelFeature::CvdTrend,
            book.cvd_trend.as_ref(),
        );
        insert_category(
            &mut values,
            TenMinuteModelFeature::DepthPressure,
            book.depth_pressure.as_ref(),
        );
    }

    TenMinuteModelInput {
        generated_at_ms: context.generated_at_ms,
        values,
    }
}

fn insert_numeric(
    values: &mut BTreeMap<TenMinuteModelFeature, TenMinuteModelValue>,
    feature: TenMinuteModelFeature,
    value: Option<f64>,
) {
    if let Some(value) = value.filter(|value| value.is_finite()) {
        values.insert(feature, TenMinuteModelValue::Numeric(value));
    }
}

fn insert_category<T: Serialize>(
    values: &mut BTreeMap<TenMinuteModelFeature, TenMinuteModelValue>,
    feature: TenMinuteModelFeature,
    value: Option<&T>,
) {
    let category = value
        .and_then(|value| serde_json::to_value(value).ok())
        .and_then(|value| value.as_str().map(str::to_string));
    if let Some(category) = category {
        values.insert(feature, TenMinuteModelValue::Category(category));
    }
}

#[cfg(test)]
mod tests {
    use crate::{
        ten_minute_context::TenMinuteBaseFeaturesV1,
        ten_minute_context::{
            TenMinuteCrossMarketFeaturesV1, TenMinuteOrderBookFeaturesV1, TenMinutePricingContextV1,
        },
        ten_minute_model::{
            BINANCE_FEATURE_ALLOWLIST, TenMinuteModelFeature, TenMinuteModelValue,
            build_ten_minute_model_input,
        },
    };

    #[test]
    fn model_input_uses_fixed_features_and_preserves_missing_values() {
        let context = TenMinutePricingContextV1 {
            schema_version: "ten_minute_pricing_context.v1".to_string(),
            generated_at_ms: 300_000,
            base: TenMinuteBaseFeaturesV1 {
                ready: true,
                window_start_ms: 0,
                z_to_strike: Some(1.25),
                remaining_volatility_bps: Some(22.0),
                ..Default::default()
            },
            order_book: TenMinuteOrderBookFeaturesV1::default(),
            cross_market: TenMinuteCrossMarketFeaturesV1::default(),
        };

        let input = build_ten_minute_model_input(&context);

        assert_eq!(
            input.values.get(&TenMinuteModelFeature::SampleMinute),
            Some(&TenMinuteModelValue::Category("M5".to_string()))
        );
        assert_eq!(
            input.values.get(&TenMinuteModelFeature::ZToStrike),
            Some(&TenMinuteModelValue::Numeric(1.25))
        );
        assert!(
            !input
                .values
                .contains_key(&TenMinuteModelFeature::MicropriceOffsetBps)
        );
        assert!(
            TenMinuteModelFeature::ALL
                .contains(&TenMinuteModelFeature::MarketCalibratedUpProbability)
        );
        assert!(
            BINANCE_FEATURE_ALLOWLIST
                .iter()
                .all(|name| !name.contains("market") && !name.contains("poly"))
        );
        assert!(
            !input
                .values
                .contains_key(&TenMinuteModelFeature::MarketCalibratedUpProbability)
        );
    }
}
