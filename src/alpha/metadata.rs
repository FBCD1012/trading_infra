use crate::{event_contract::EventContractPayoff, types::MarketDirection};

use super::{rule::AlphaRuleConfig, types::AlphaRuleId};

pub const REFERENCE_EXPECTANCY_SOURCE: &str = "reference-prior-fixed-payoff-v2";
pub const LEGACY_EXPECTANCY_SOURCE: &str = "legacy-heuristic-v0";

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AlphaRuleMetadata {
    pub id: AlphaRuleId,
    pub label: &'static str,
    pub direction: MarketDirection,
    pub default_config: AlphaRuleConfig,
    pub baseline_win_rate: f64,
}

impl AlphaRuleMetadata {
    pub fn with_config(mut self, config: AlphaRuleConfig) -> Self {
        self.default_config = config;
        self
    }
}

pub fn alpha_rule_metadata(rule_id: AlphaRuleId) -> AlphaRuleMetadata {
    match rule_id {
        AlphaRuleId::E3rLong => AlphaRuleMetadata {
            id: rule_id,
            label: rule_id.label(),
            direction: MarketDirection::Long,
            default_config: AlphaRuleConfig::new(),
            baseline_win_rate: 0.620,
        },
        AlphaRuleId::E3rLongPbConfirm => AlphaRuleMetadata {
            id: rule_id,
            label: rule_id.label(),
            direction: MarketDirection::Long,
            default_config: AlphaRuleConfig::new(),
            baseline_win_rate: 0.800,
        },
        AlphaRuleId::E3rShort => AlphaRuleMetadata {
            id: rule_id,
            label: rule_id.label(),
            direction: MarketDirection::Short,
            default_config: AlphaRuleConfig::new(),
            baseline_win_rate: 0.620,
        },
        AlphaRuleId::E3rShortPbConfirm => AlphaRuleMetadata {
            id: rule_id,
            label: rule_id.label(),
            direction: MarketDirection::Short,
            default_config: AlphaRuleConfig::new(),
            baseline_win_rate: 0.870,
        },
        AlphaRuleId::R2lHqPbDeep => AlphaRuleMetadata {
            id: rule_id,
            label: rule_id.label(),
            direction: MarketDirection::Long,
            default_config: AlphaRuleConfig::new(),
            baseline_win_rate: 0.714,
        },
        AlphaRuleId::R2lHqPbDeepConfirm => AlphaRuleMetadata {
            id: rule_id,
            label: rule_id.label(),
            direction: MarketDirection::Long,
            default_config: AlphaRuleConfig::new(),
            baseline_win_rate: 0.667,
        },
        AlphaRuleId::R2lHqStUpper => AlphaRuleMetadata {
            id: rule_id,
            label: rule_id.label(),
            direction: MarketDirection::Long,
            default_config: AlphaRuleConfig::new(),
            baseline_win_rate: 0.682,
        },
        AlphaRuleId::R2lPbDeep => AlphaRuleMetadata {
            id: rule_id,
            label: rule_id.label(),
            direction: MarketDirection::Long,
            default_config: AlphaRuleConfig::new(),
            baseline_win_rate: 0.688,
        },
        AlphaRuleId::R2lStFar => AlphaRuleMetadata {
            id: rule_id,
            label: rule_id.label(),
            direction: MarketDirection::Long,
            default_config: AlphaRuleConfig::new(),
            baseline_win_rate: 0.693,
        },
        AlphaRuleId::MsrRevLong => AlphaRuleMetadata {
            id: rule_id,
            label: rule_id.label(),
            direction: MarketDirection::Long,
            default_config: AlphaRuleConfig::new(),
            baseline_win_rate: 0.635,
        },
        AlphaRuleId::R2sHq => AlphaRuleMetadata {
            id: rule_id,
            label: rule_id.label(),
            direction: MarketDirection::Short,
            default_config: AlphaRuleConfig::new(),
            baseline_win_rate: 0.650,
        },
        AlphaRuleId::R2sStFar => AlphaRuleMetadata {
            id: rule_id,
            label: rule_id.label(),
            direction: MarketDirection::Short,
            default_config: AlphaRuleConfig::new(),
            baseline_win_rate: 0.667,
        },
        AlphaRuleId::S2cShortOiDepthCvd => AlphaRuleMetadata {
            id: rule_id,
            label: rule_id.label(),
            direction: MarketDirection::Short,
            default_config: AlphaRuleConfig::new(),
            baseline_win_rate: 0.8125,
        },
        AlphaRuleId::SseLongCont => AlphaRuleMetadata {
            id: rule_id,
            label: rule_id.label(),
            direction: MarketDirection::Long,
            default_config: AlphaRuleConfig::new(),
            baseline_win_rate: 0.4579,
        },
        AlphaRuleId::SseShortBreak => AlphaRuleMetadata {
            id: rule_id,
            label: rule_id.label(),
            direction: MarketDirection::Short,
            default_config: AlphaRuleConfig::new(),
            baseline_win_rate: 0.5398,
        },
    }
}

pub fn default_rule_config(rule_id: AlphaRuleId) -> AlphaRuleConfig {
    alpha_rule_metadata(rule_id).default_config
}

pub fn baseline_expectancy(rule_id: AlphaRuleId) -> (f64, f64) {
    let metadata = alpha_rule_metadata(rule_id);
    (
        metadata.baseline_win_rate,
        EventContractPayoff::standard().expectancy_r(metadata.baseline_win_rate),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn metadata_covers_all_alpha_rules() {
        for rule_id in AlphaRuleId::default_order() {
            let metadata = alpha_rule_metadata(rule_id);
            assert_eq!(metadata.id, rule_id);
            assert_eq!(metadata.label, rule_id.label());
            assert!(metadata.default_config.min_liquidity_score > 0);
            assert!(metadata.baseline_win_rate > 0.0);
            assert!(baseline_expectancy(rule_id).1.is_finite());
        }
    }

    #[test]
    fn active_short_rules_default_to_ten_minute_event_horizon() {
        let hq = alpha_rule_metadata(AlphaRuleId::R2sHq);
        let st_far = alpha_rule_metadata(AlphaRuleId::R2sStFar);

        assert_eq!(hq.default_config.min_liquidity_score, 60);
        assert_eq!(st_far.default_config.min_liquidity_score, 60);
        assert_eq!(st_far.baseline_win_rate, 0.667);
        assert!((baseline_expectancy(AlphaRuleId::R2sStFar).1 - 0.2006).abs() < 1e-12);
    }

    #[test]
    fn every_baseline_expectancy_matches_the_fixed_event_payoff() {
        let payoff = crate::event_contract::EventContractPayoff::standard();

        for rule_id in AlphaRuleId::default_order() {
            let (win_rate, expectancy_r) = baseline_expectancy(rule_id);
            let expected = payoff.expectancy_r(win_rate);
            assert!(
                (expectancy_r - expected).abs() < 1e-12,
                "{} expectancy mismatch: win_rate={win_rate:.4} expected={expected:+.4} actual={expectancy_r:+.4}",
                rule_id.label()
            );
        }
    }
}
