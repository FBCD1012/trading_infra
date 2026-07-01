use crate::types::{MarketDirection, StaircasePhase};

use super::super::{
    metadata::default_rule_config,
    rule::{AlphaContext, AlphaRule, AlphaRuleConfig, alpha_candidate, unmatched_blockers},
    types::{AlphaCandidate, AlphaRuleId},
};

pub struct SseShortBreakRule {
    config: AlphaRuleConfig,
}

impl SseShortBreakRule {
    pub fn new(config: AlphaRuleConfig) -> Self {
        Self { config }
    }
}

impl Default for SseShortBreakRule {
    fn default() -> Self {
        Self::new(default_rule_config(AlphaRuleId::SseShortBreak))
    }
}

impl AlphaRule for SseShortBreakRule {
    fn id(&self) -> AlphaRuleId {
        AlphaRuleId::SseShortBreak
    }

    fn direction(&self) -> MarketDirection {
        MarketDirection::Short
    }

    fn config(&self) -> AlphaRuleConfig {
        self.config
    }

    fn evaluate(&self, context: &AlphaContext<'_>) -> AlphaCandidate {
        let staircase = &context.features.staircase;
        let us_session = super::super::rule::features_session_bucket(context.features) == "us";
        let volume_confirmed = staircase.trigger_volume_ratio_20 >= 1.0;
        let timely_breakdown = staircase.breakdown_age_bars.is_some_and(|age| age <= 2);
        let bearish_trigger_bar = staircase.trigger_bar_return_bps <= 0.0;
        let terminal_extension = staircase
            .peak_supertrend_distance_bps
            .is_some_and(|distance| distance >= 25.0);
        let matched = staircase.ready
            && staircase.phase == StaircasePhase::Breakdown
            && staircase.phase_started
            && staircase.breakdown_confirmed
            && staircase.push_count >= 3
            && terminal_extension
            && us_session
            && volume_confirmed
            && timely_breakdown
            && bearish_trigger_bar
            && staircase.base_bars <= 12
            && staircase.impulse_bps >= 40.0
            && staircase.quality_score >= 60;
        alpha_candidate(
            self.id(),
            self.direction(),
            self.config(),
            context.features,
            matched,
            vec![
                "rising staircase terminal breakdown".into(),
                "last base and Supertrend support failed".into(),
            ],
            unmatched_blockers(
                context.features,
                &[
                    ("staircase ready", staircase.ready),
                    (
                        "breakdown phase",
                        staircase.phase == StaircasePhase::Breakdown,
                    ),
                    ("new breakdown phase", staircase.phase_started),
                    (
                        "confirmed last-base breakdown",
                        staircase.breakdown_confirmed,
                    ),
                    ("at least three prior pushes", staircase.push_count >= 3),
                    ("terminal extension >=25bps", terminal_extension),
                    ("US session", us_session),
                    ("20-bar volume ratio >=1", volume_confirmed),
                    ("breakdown age <=2 bars", timely_breakdown),
                    ("bearish trigger bar", bearish_trigger_bar),
                    ("last base age <=12 bars", staircase.base_bars <= 12),
                    ("staircase impulse >=40bps", staircase.impulse_bps >= 40.0),
                    ("staircase quality >=60", staircase.quality_score >= 60),
                ],
            ),
        )
    }
}
