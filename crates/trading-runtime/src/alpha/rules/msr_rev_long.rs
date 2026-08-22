use crate::types::{
    CvdTrend, DataConfidence, DepthPressure, FeatureSnapshot, MarketDirection,
    MultiWindowFlowState, VolumeProfilePosition,
};

use super::super::{
    metadata::default_rule_config,
    rule::{AlphaContext, AlphaRule, AlphaRuleConfig, alpha_candidate, unmatched_blockers},
    types::{AlphaCandidate, AlphaRuleId},
};

const HIGH_VOLATILITY_60S_BPS: f64 = 5.0;
const FAST_LIQUIDITY_LATENCY_MS: i64 = 500;

pub struct MsrRevLongRule {
    config: AlphaRuleConfig,
}

impl MsrRevLongRule {
    pub fn new(config: AlphaRuleConfig) -> Self {
        Self { config }
    }
}

impl Default for MsrRevLongRule {
    fn default() -> Self {
        Self::new(default_rule_config(AlphaRuleId::MsrRevLong))
    }
}

impl AlphaRule for MsrRevLongRule {
    fn id(&self) -> AlphaRuleId {
        AlphaRuleId::MsrRevLong
    }

    fn direction(&self) -> MarketDirection {
        MarketDirection::Long
    }

    fn config(&self) -> AlphaRuleConfig {
        self.config
    }

    fn evaluate(&self, context: &AlphaContext<'_>) -> AlphaCandidate {
        let features = context.features;
        let checks = [
            (
                "realtime microstructure ready",
                features.microstructure.ready,
            ),
            (
                "EffectiveImpulse flow state",
                features.microstructure.flow_state == Some(MultiWindowFlowState::EffectiveImpulse),
            ),
            (
                "down CVD reversal premise",
                features.microstructure.cvd_trend == Some(CvdTrend::Down),
            ),
            (
                "mixed depth pressure",
                features.microstructure.depth_pressure == Some(DepthPressure::Mixed),
            ),
            (
                "below 10m value area",
                features.microstructure.vp_10m_position
                    == Some(VolumeProfilePosition::BelowValueArea),
            ),
            ("60s high volatility >= 5bps", high_volatility(features)),
            (
                "high liquidity confidence",
                features.microstructure.data_confidence == Some(DataConfidence::High),
            ),
            (
                "execution-grade liquidity",
                features.microstructure.execution_grade,
            ),
            ("fast liquidity latency <= 500ms", fast_latency(features)),
        ];
        let matched = checks.iter().all(|(_, passed)| *passed);

        alpha_candidate(
            self.id(),
            self.direction(),
            self.config(),
            features,
            matched,
            vec![
                "microstructure sell impulse reversal below value area".into(),
                "EffectiveImpulse + CVD down + mixed depth".into(),
                "research/paper only; fixed 600s event settlement".into(),
            ],
            unmatched_blockers(features, &checks),
        )
    }
}

fn high_volatility(features: &FeatureSnapshot) -> bool {
    features
        .microstructure
        .price_change_60s_bps
        .is_some_and(|value| value.is_finite() && value.abs() >= HIGH_VOLATILITY_60S_BPS)
}

fn fast_latency(features: &FeatureSnapshot) -> bool {
    features
        .microstructure
        .max_latency_ms
        .is_some_and(|latency| (0..=FAST_LIQUIDITY_LATENCY_MS).contains(&latency))
}
