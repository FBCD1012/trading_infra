use crate::types::{MarketDirection, WavePattern};

use super::super::{
    metadata::default_rule_config,
    rule::{
        AlphaContext, AlphaRule, AlphaRuleConfig, alpha_candidate, features_session_bucket,
        matches_e3r_short_pullback_confirm, unmatched_blockers,
    },
    types::{AlphaCandidate, AlphaRuleId},
};

pub struct E3rShortPbConfirmRule {
    config: AlphaRuleConfig,
}

impl E3rShortPbConfirmRule {
    pub fn new(config: AlphaRuleConfig) -> Self {
        Self { config }
    }
}

impl Default for E3rShortPbConfirmRule {
    fn default() -> Self {
        Self::new(default_rule_config(AlphaRuleId::E3rShortPbConfirm))
    }
}

impl AlphaRule for E3rShortPbConfirmRule {
    fn id(&self) -> AlphaRuleId {
        AlphaRuleId::E3rShortPbConfirm
    }

    fn direction(&self) -> MarketDirection {
        MarketDirection::Short
    }

    fn config(&self) -> AlphaRuleConfig {
        self.config
    }

    fn evaluate(&self, context: &AlphaContext<'_>) -> AlphaCandidate {
        let features = context.features;
        alpha_candidate(
            self.id(),
            self.direction(),
            self.config(),
            features,
            matches_e3r_short_pullback_confirm(features),
            vec![
                "three-push pullback short alpha".into(),
                "US mid EMA25 pullback reclaimed with 3+ confirmations".into(),
            ],
            unmatched_blockers(
                features,
                &[
                    (
                        "three-push pullback short pattern",
                        features.wave_structure.pattern == WavePattern::ThreePushPullbackShort,
                    ),
                    (
                        "wave sentiment >=65",
                        features.wave_structure.sentiment_score >= 65,
                    ),
                    ("US session", features_session_bucket(features) == "us"),
                    (
                        "mid EMA short pullback touched EMA25 only",
                        features.pullback.ready
                            && features.pullback.ema_stack_direction == MarketDirection::Short
                            && features
                                .pullback
                                .depth_bps
                                .is_some_and(|depth| depth > 12.0 && depth <= 35.0)
                            && features.pullback.touched_ema25
                            && !features.pullback.touched_supertrend
                            && features.pullback.reclaimed_ema7,
                    ),
                    (
                        "3+ pullback confirmations",
                        features.pullback.confirmation_bars_after_touch >= 3,
                    ),
                ],
            ),
        )
    }
}
