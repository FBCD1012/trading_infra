use crate::{alpha::StagedAlphaCandidate, types::MarketDecision};

use super::App;

impl App {
    pub(super) fn observe_alpha_window_event(&mut self, decision: &mut MarketDecision) {
        let staged_candidates = decision
            .alpha_candidates
            .iter()
            .filter_map(|candidate| {
                self.config
                    .alpha
                    .stage_for_rule_id(candidate.rule_id)
                    .map(|stage| StagedAlphaCandidate::new(candidate.clone(), stage))
            })
            .collect::<Vec<_>>();
        let observed_at_ms = decision
            .liquidity_context
            .as_ref()
            .map(|snapshot| snapshot.generated_at.timestamp_millis())
            .unwrap_or(decision.ts);
        let snapshot_price = decision
            .liquidity_context
            .as_ref()
            .map(|snapshot| snapshot.snapshot.liquidity_map.current_price)
            .filter(|price| *price > 0.0);
        let current_price = snapshot_price.unwrap_or(self.live_window.current_price);

        if let Some(observation) = self.alpha_window_events.observe(
            &self.config.futures_pair,
            observed_at_ms,
            current_price,
            &staged_candidates,
        ) {
            decision.alpha_triggered_now = observation.triggered_now;
            decision.alpha_window_event = Some(observation.event);
        } else {
            decision.alpha_triggered_now.clear();
            decision.alpha_window_event = None;
        }
    }
}
