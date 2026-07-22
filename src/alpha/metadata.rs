use crate::types::MarketDirection;

use super::{rule::AlphaRuleConfig, types::AlphaRuleId};

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AlphaRuleMetadata {
    pub id: AlphaRuleId,
    pub label: &'static str,
    pub direction: MarketDirection,
    pub default_config: AlphaRuleConfig,
    pub baseline_win_rate: f64,
    pub baseline_expectancy_r: f64,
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
            default_config: AlphaRuleConfig::new(10.0, 10),
            baseline_win_rate: 0.620,
            baseline_expectancy_r: 0.116,
        },
        AlphaRuleId::E3rLongPbConfirm => AlphaRuleMetadata {
            id: rule_id,
            label: rule_id.label(),
            direction: MarketDirection::Long,
            default_config: AlphaRuleConfig::new(12.0, 10),
            baseline_win_rate: 0.800,
            baseline_expectancy_r: 0.590,
        },
        AlphaRuleId::E3rShort => AlphaRuleMetadata {
            id: rule_id,
            label: rule_id.label(),
            direction: MarketDirection::Short,
            default_config: AlphaRuleConfig::new(10.0, 10),
            baseline_win_rate: 0.620,
            baseline_expectancy_r: 0.116,
        },
        AlphaRuleId::E3rShortPbConfirm => AlphaRuleMetadata {
            id: rule_id,
            label: rule_id.label(),
            direction: MarketDirection::Short,
            default_config: AlphaRuleConfig::new(10.0, 10),
            baseline_win_rate: 0.870,
            baseline_expectancy_r: 0.565,
        },
        AlphaRuleId::R2lHqPbDeep => AlphaRuleMetadata {
            id: rule_id,
            label: rule_id.label(),
            direction: MarketDirection::Long,
            default_config: AlphaRuleConfig::new(13.0, 10),
            baseline_win_rate: 0.714,
            baseline_expectancy_r: 0.297,
        },
        AlphaRuleId::R2lHqPbDeepConfirm => AlphaRuleMetadata {
            id: rule_id,
            label: rule_id.label(),
            direction: MarketDirection::Long,
            default_config: AlphaRuleConfig::new(13.0, 10),
            baseline_win_rate: 0.667,
            baseline_expectancy_r: 0.279,
        },
        AlphaRuleId::R2lHqStUpper => AlphaRuleMetadata {
            id: rule_id,
            label: rule_id.label(),
            direction: MarketDirection::Long,
            default_config: AlphaRuleConfig::new(13.0, 15),
            baseline_win_rate: 0.682,
            baseline_expectancy_r: 0.288,
        },
        AlphaRuleId::R2lPbDeep => AlphaRuleMetadata {
            id: rule_id,
            label: rule_id.label(),
            direction: MarketDirection::Long,
            default_config: AlphaRuleConfig::new(12.0, 10),
            baseline_win_rate: 0.688,
            baseline_expectancy_r: 0.239,
        },
        AlphaRuleId::R2lStFar => AlphaRuleMetadata {
            id: rule_id,
            label: rule_id.label(),
            direction: MarketDirection::Long,
            default_config: AlphaRuleConfig::new(13.0, 10),
            baseline_win_rate: 0.693,
            baseline_expectancy_r: 0.248,
        },
        AlphaRuleId::MsrRevLong => AlphaRuleMetadata {
            id: rule_id,
            label: rule_id.label(),
            direction: MarketDirection::Long,
            default_config: AlphaRuleConfig::new(10.0, 10),
            baseline_win_rate: 0.635,
            baseline_expectancy_r: 0.143,
        },
        AlphaRuleId::R2sHq => AlphaRuleMetadata {
            id: rule_id,
            label: rule_id.label(),
            direction: MarketDirection::Short,
            default_config: AlphaRuleConfig::new(8.0, 10),
            baseline_win_rate: 0.650,
            baseline_expectancy_r: 0.220,
        },
        AlphaRuleId::R2sStFar => AlphaRuleMetadata {
            id: rule_id,
            label: rule_id.label(),
            direction: MarketDirection::Short,
            default_config: AlphaRuleConfig::new(8.0, 10),
            baseline_win_rate: 0.667,
            baseline_expectancy_r: 0.220,
        },
        AlphaRuleId::S2cShortOiDepthCvd => AlphaRuleMetadata {
            id: rule_id,
            label: rule_id.label(),
            direction: MarketDirection::Short,
            default_config: AlphaRuleConfig::new(20.0, 10),
            baseline_win_rate: 0.8125,
            baseline_expectancy_r: 0.4625,
        },
        AlphaRuleId::SseLongCont => AlphaRuleMetadata {
            id: rule_id,
            label: rule_id.label(),
            direction: MarketDirection::Long,
            default_config: AlphaRuleConfig::new(10.0, 10),
            baseline_win_rate: 0.4579,
            baseline_expectancy_r: -0.176,
        },
        AlphaRuleId::SseShortBreak => AlphaRuleMetadata {
            id: rule_id,
            label: rule_id.label(),
            direction: MarketDirection::Short,
            default_config: AlphaRuleConfig::new(10.0, 10),
            baseline_win_rate: 0.5398,
            baseline_expectancy_r: -0.028,
        },
    }
}

pub fn default_rule_config(rule_id: AlphaRuleId) -> AlphaRuleConfig {
    alpha_rule_metadata(rule_id).default_config
}

pub fn baseline_expectancy(rule_id: AlphaRuleId) -> (f64, f64) {
    let metadata = alpha_rule_metadata(rule_id);
    (metadata.baseline_win_rate, metadata.baseline_expectancy_r)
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
            assert!(metadata.default_config.risk_bps > 0.0);
            assert!(metadata.default_config.max_hold_minutes > 0);
            assert!(metadata.baseline_win_rate > 0.0);
            if matches!(
                rule_id,
                AlphaRuleId::SseLongCont | AlphaRuleId::SseShortBreak
            ) {
                assert!(metadata.baseline_expectancy_r.is_finite());
            } else {
                assert!(metadata.baseline_expectancy_r > 0.0);
            }
        }
    }

    #[test]
    fn active_short_rules_default_to_ten_minute_event_horizon() {
        let hq = alpha_rule_metadata(AlphaRuleId::R2sHq);
        let st_far = alpha_rule_metadata(AlphaRuleId::R2sStFar);

        assert_eq!(hq.default_config.max_hold_minutes, 10);
        assert_eq!(st_far.default_config.risk_bps, 8.0);
        assert_eq!(st_far.default_config.max_hold_minutes, 10);
        assert_eq!(st_far.baseline_win_rate, 0.667);
        assert_eq!(st_far.baseline_expectancy_r, 0.220);
    }
}
