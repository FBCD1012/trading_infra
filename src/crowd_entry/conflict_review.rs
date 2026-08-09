use anyhow::ensure;
use serde::{Deserialize, Serialize};

use crate::crowd_entry::{
    advice::EventContractDirection,
    forecast::ForecastDirection,
    monte_carlo::{
        MonteCarloEstimateV1, MonteCarloReadiness, MonteCarloSimulationConfig,
        simulate_order_flow_with_path_seed,
    },
    monte_carlo_input::MonteCarloInputV1,
    path_monte_carlo::CrowdPathContextV1,
};

pub const OPPOSITE_EPISODE_VERSION: &str = "crowd_entry_opposite_episode.v1";
pub const PAIRED_REVIEW_VERSION: &str = "crowd_entry_paired_review.v1";
const FULL_SIGNAL_HORIZON_MS: i64 = 600_000;

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct OppositeEpisodeConfigV1 {
    pub min_opposite_probability: f64,
    pub min_probability_migration: f64,
    pub min_evidence_categories: usize,
    pub recovery_original_probability: f64,
    pub recovery_opposite_probability: f64,
}

impl OppositeEpisodeConfigV1 {
    fn validate(self) -> anyhow::Result<Self> {
        for probability in [
            self.min_opposite_probability,
            self.min_probability_migration,
            self.recovery_original_probability,
            self.recovery_opposite_probability,
        ] {
            ensure!(
                probability.is_finite() && (0.0..=1.0).contains(&probability),
                "invalid opposite episode probability boundary"
            );
        }
        ensure!(
            self.min_evidence_categories > 0,
            "opposite event needs at least one evidence category"
        );
        Ok(self)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct OppositeEvidenceV1 {
    pub observed_at_ms: i64,
    pub previous_opposite_probability: f64,
    pub opposite_probability: f64,
    pub original_probability: f64,
    pub aggressive_flow_reversed: bool,
    pub cvd_reversed_or_collapsed: bool,
    pub zone_reclaimed_or_lost: bool,
    pub depth_absorption_or_migration: bool,
    pub oi_price_support: bool,
    pub original_transmission_failed: bool,
}

impl OppositeEvidenceV1 {
    fn validate(self) -> anyhow::Result<Self> {
        ensure!(
            self.observed_at_ms >= 0,
            "opposite event timestamp is negative"
        );
        for probability in [
            self.previous_opposite_probability,
            self.opposite_probability,
            self.original_probability,
        ] {
            ensure!(
                probability.is_finite() && (0.0..=1.0).contains(&probability),
                "invalid opposite evidence probability"
            );
        }
        Ok(self)
    }

    fn evidence_category_count(self) -> usize {
        [
            self.aggressive_flow_reversed,
            self.cvd_reversed_or_collapsed,
            self.zone_reclaimed_or_lost,
            self.depth_absorption_or_migration,
            self.oi_price_support,
            self.original_transmission_failed,
        ]
        .into_iter()
        .filter(|present| *present)
        .count()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OppositeEpisodeV1 {
    pub version: String,
    pub reverse_event_id: String,
    pub candidate_id: String,
    pub original_direction: ForecastDirection,
    pub observed_at_ms: i64,
    pub episode_ordinal: u64,
}

#[derive(Debug, Clone)]
struct ActiveEpisode {
    candidate_id: String,
    original_direction: ForecastDirection,
}

#[derive(Debug, Clone)]
pub struct OppositeEpisodeDetector {
    config: OppositeEpisodeConfigV1,
    active: Option<ActiveEpisode>,
    next_ordinal: u64,
}

impl OppositeEpisodeDetector {
    pub fn new(config: OppositeEpisodeConfigV1) -> anyhow::Result<Self> {
        Ok(Self {
            config: config.validate()?,
            active: None,
            next_ordinal: 1,
        })
    }

    pub fn observe(
        &mut self,
        candidate_id: &str,
        original_direction: ForecastDirection,
        evidence: OppositeEvidenceV1,
    ) -> anyhow::Result<Option<OppositeEpisodeV1>> {
        ensure!(!candidate_id.trim().is_empty(), "candidate id is empty");
        let evidence = evidence.validate()?;
        if self.active.as_ref().is_some_and(|active| {
            active.candidate_id != candidate_id || active.original_direction != original_direction
        }) {
            self.active = None;
        }
        if self.active.is_some() {
            if evidence.original_probability >= self.config.recovery_original_probability
                && evidence.opposite_probability <= self.config.recovery_opposite_probability
            {
                self.active = None;
            }
            return Ok(None);
        }
        let migration = evidence.opposite_probability - evidence.previous_opposite_probability;
        let material = evidence.opposite_probability >= self.config.min_opposite_probability
            && migration >= self.config.min_probability_migration
            && evidence.evidence_category_count() >= self.config.min_evidence_categories;
        if !material {
            return Ok(None);
        }
        let ordinal = self.next_ordinal;
        self.next_ordinal = self.next_ordinal.saturating_add(1);
        let reverse_event_id = format!(
            "crowd-entry-reverse:v1:{candidate_id}:{}:{ordinal}:{}",
            original_direction.as_str(),
            evidence.observed_at_ms
        );
        self.active = Some(ActiveEpisode {
            candidate_id: candidate_id.to_owned(),
            original_direction,
        });
        Ok(Some(OppositeEpisodeV1 {
            version: OPPOSITE_EPISODE_VERSION.to_owned(),
            reverse_event_id,
            candidate_id: candidate_id.to_owned(),
            original_direction,
            observed_at_ms: evidence.observed_at_ms,
            episode_ordinal: ordinal,
        }))
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PairedMonteCarloComparisonV1 {
    pub version: String,
    pub seed: u64,
    pub before: MonteCarloEstimateV1,
    pub after: MonteCarloEstimateV1,
    pub p_up_migration: f64,
    pub p_down_migration: f64,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct ConflictDecisionConfigV1 {
    pub formal_min_conservative_probability: f64,
    pub min_probability_gap: f64,
    pub min_reverse_migration: f64,
    pub min_batch_direction_agreement: f64,
}

impl ConflictDecisionConfigV1 {
    fn validate(self) -> anyhow::Result<Self> {
        for probability in [
            self.formal_min_conservative_probability,
            self.min_probability_gap,
            self.min_reverse_migration,
            self.min_batch_direction_agreement,
        ] {
            ensure!(
                probability.is_finite() && (0.0..=1.0).contains(&probability),
                "invalid conflict decision probability boundary"
            );
        }
        ensure!(
            self.formal_min_conservative_probability >= 0.5,
            "conflict decision probability must be at least 0.5"
        );
        Ok(self)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ConflictReviewDecisionV1 {
    AcceptOriginal(EventContractDirection),
    AcceptOpposite(EventContractDirection),
    Unresolved,
    Cancel,
}

pub fn decide_review(
    comparison: &PairedMonteCarloComparisonV1,
    original_direction: EventContractDirection,
    market_transmission: bool,
    structure_valid: bool,
    config: ConflictDecisionConfigV1,
) -> anyhow::Result<ConflictReviewDecisionV1> {
    let config = config.validate()?;
    if !structure_valid {
        return Ok(ConflictReviewDecisionV1::Cancel);
    }
    if !market_transmission {
        return Ok(ConflictReviewDecisionV1::Unresolved);
    }
    ensure!(
        comparison.before.readiness == MonteCarloReadiness::Ready
            && comparison.after.readiness == MonteCarloReadiness::Ready,
        "conflict decision requires ready paired estimates"
    );
    let after_up = required(comparison.after.p_up, "after p_up")?;
    let after_down = required(comparison.after.p_down, "after p_down")?;
    if (after_up - after_down).abs() < config.min_probability_gap {
        return Ok(ConflictReviewDecisionV1::Unresolved);
    }
    let selected = if required(
        comparison.after.p_up_conservative,
        "after conservative p_up",
    )? >= config.formal_min_conservative_probability
        && required(
            comparison.after.p_up_batch_agreement,
            "after UP batch agreement",
        )? >= config.min_batch_direction_agreement
    {
        Some(EventContractDirection::Up)
    } else if required(
        comparison.after.p_down_conservative,
        "after conservative p_down",
    )? >= config.formal_min_conservative_probability
        && required(
            comparison.after.p_down_batch_agreement,
            "after DOWN batch agreement",
        )? >= config.min_batch_direction_agreement
    {
        Some(EventContractDirection::Down)
    } else {
        None
    };
    let Some(selected) = selected else {
        return Ok(ConflictReviewDecisionV1::Unresolved);
    };
    if selected == original_direction {
        return Ok(ConflictReviewDecisionV1::AcceptOriginal(selected));
    }
    let selected_migration = match selected {
        EventContractDirection::Up => comparison.p_up_migration,
        EventContractDirection::Down => comparison.p_down_migration,
    };
    if selected_migration >= config.min_reverse_migration {
        Ok(ConflictReviewDecisionV1::AcceptOpposite(selected))
    } else {
        Ok(ConflictReviewDecisionV1::Unresolved)
    }
}

fn required(value: Option<f64>, name: &str) -> anyhow::Result<f64> {
    value.ok_or_else(|| anyhow::anyhow!("conflict comparison is missing {name}"))
}

#[allow(clippy::too_many_arguments)]
pub fn review_pair(
    before_input: &MonteCarloInputV1,
    after_input: &MonteCarloInputV1,
    config: MonteCarloSimulationConfig,
    before_context: &CrowdPathContextV1,
    after_context: &CrowdPathContextV1,
    seed: u64,
) -> anyhow::Result<PairedMonteCarloComparisonV1> {
    for input in [before_input, after_input] {
        ensure!(
            input.target_ts_ms.checked_sub(input.observed_at_ms) == Some(FULL_SIGNAL_HORIZON_MS),
            "paired conflict review requires a fresh full 600-second horizon"
        );
    }
    let before = simulate_order_flow_with_path_seed(before_input, config, before_context, seed)?;
    let after = simulate_order_flow_with_path_seed(after_input, config, after_context, seed)?;
    ensure!(
        before.readiness == MonteCarloReadiness::Ready
            && after.readiness == MonteCarloReadiness::Ready,
        "paired conflict review requires two ready estimates"
    );
    let before_up = before
        .p_up
        .ok_or_else(|| anyhow::anyhow!("before estimate is missing p_up"))?;
    let after_up = after
        .p_up
        .ok_or_else(|| anyhow::anyhow!("after estimate is missing p_up"))?;
    let before_down = before
        .p_down
        .ok_or_else(|| anyhow::anyhow!("before estimate is missing p_down"))?;
    let after_down = after
        .p_down
        .ok_or_else(|| anyhow::anyhow!("after estimate is missing p_down"))?;
    Ok(PairedMonteCarloComparisonV1 {
        version: PAIRED_REVIEW_VERSION.to_owned(),
        seed,
        before,
        after,
        p_up_migration: after_up - before_up,
        p_down_migration: after_down - before_down,
    })
}

#[cfg(test)]
mod tests {
    use super::{
        ConflictDecisionConfigV1, ConflictReviewDecisionV1, OppositeEpisodeConfigV1,
        OppositeEpisodeDetector, OppositeEvidenceV1, PAIRED_REVIEW_VERSION,
        PairedMonteCarloComparisonV1, decide_review, review_pair,
    };
    use crate::crowd_entry::{
        advice::EventContractDirection,
        forecast::{ForecastDirection, ZoneBand},
        monte_carlo::{
            MonteCarloEstimateV1, MonteCarloParameterSnapshotV1, MonteCarloSimulationConfig,
        },
        monte_carlo_input::{
            MonteCarloInputObservationV1, MonteCarloTradeV1, build_monte_carlo_input,
        },
        path_monte_carlo::CrowdPathContextV1,
    };

    fn detector() -> OppositeEpisodeDetector {
        OppositeEpisodeDetector::new(OppositeEpisodeConfigV1 {
            min_opposite_probability: 0.55,
            min_probability_migration: 0.08,
            min_evidence_categories: 2,
            recovery_original_probability: 0.55,
            recovery_opposite_probability: 0.45,
        })
        .unwrap()
    }

    fn opposite_evidence(observed_at_ms: i64) -> OppositeEvidenceV1 {
        OppositeEvidenceV1 {
            observed_at_ms,
            previous_opposite_probability: 0.34,
            opposite_probability: 0.58,
            original_probability: 0.32,
            aggressive_flow_reversed: true,
            cvd_reversed_or_collapsed: true,
            zone_reclaimed_or_lost: false,
            depth_absorption_or_migration: false,
            oi_price_support: false,
            original_transmission_failed: false,
        }
    }

    #[test]
    fn one_opposite_episode_requests_one_review() {
        let mut detector = detector();

        let first = detector
            .observe(
                "candidate-1",
                ForecastDirection::Long,
                opposite_evidence(1_000),
            )
            .unwrap();
        let repeated = detector
            .observe(
                "candidate-1",
                ForecastDirection::Long,
                opposite_evidence(1_500),
            )
            .unwrap();

        assert!(first.is_some());
        assert!(repeated.is_none());
    }

    #[test]
    fn recovery_allows_a_new_opposite_episode() {
        let mut detector = detector();
        let first = detector
            .observe(
                "candidate-1",
                ForecastDirection::Long,
                opposite_evidence(1_000),
            )
            .unwrap()
            .unwrap();
        let mut recovered = opposite_evidence(2_000);
        recovered.previous_opposite_probability = 0.48;
        recovered.opposite_probability = 0.31;
        recovered.original_probability = 0.62;
        recovered.aggressive_flow_reversed = false;
        recovered.cvd_reversed_or_collapsed = false;
        assert!(
            detector
                .observe("candidate-1", ForecastDirection::Long, recovered)
                .unwrap()
                .is_none()
        );

        let second = detector
            .observe(
                "candidate-1",
                ForecastDirection::Long,
                opposite_evidence(3_000),
            )
            .unwrap()
            .unwrap();

        assert_ne!(first.reverse_event_id, second.reverse_event_id);
    }

    #[test]
    fn one_evidence_category_does_not_create_an_opposite_event() {
        let mut detector = detector();
        let mut weak = opposite_evidence(1_000);
        weak.cvd_reversed_or_collapsed = false;

        assert!(
            detector
                .observe("candidate-1", ForecastDirection::Long, weak)
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn paired_review_uses_one_seed_and_reports_probability_migration() {
        let before = input("before", 60_000, 36.0, 4.0, 90.0, 50.0);
        let after = input("after", 61_000, 4.0, 36.0, 50.0, 90.0);
        let context = CrowdPathContextV1 {
            primary_direction: ForecastDirection::Long,
            entry_zone: ZoneBand::normalized(100.0, 10.0).unwrap(),
            adverse_liquidity_zone: ZoneBand::normalized(99.5, 10.0).unwrap(),
        };

        let comparison = review_pair(
            &before,
            &after,
            MonteCarloSimulationConfig {
                path_count: 1_000,
                batch_count: 10,
                step_secs: 5,
                advice_threshold: 0.57,
            },
            &context,
            &context,
            99,
        )
        .unwrap();

        assert_eq!(comparison.before.seed, comparison.after.seed);
        assert_eq!(comparison.before.seed, 99);
        assert!(
            (comparison.p_up_migration
                - (comparison.after.p_up.unwrap() - comparison.before.p_up.unwrap()))
            .abs()
                < 1e-12
        );
        assert!(
            (comparison.p_down_migration
                - (comparison.after.p_down.unwrap() - comparison.before.p_down.unwrap()))
            .abs()
                < 1e-12
        );
    }

    #[test]
    fn decisive_opposite_probability_accepts_the_opposite_direction() {
        let comparison = comparison(0.60, 0.39);

        assert_eq!(
            decide_review(
                &comparison,
                EventContractDirection::Up,
                true,
                true,
                decision_config(),
            )
            .unwrap(),
            ConflictReviewDecisionV1::AcceptOpposite(EventContractDirection::Down)
        );
    }

    #[test]
    fn insufficient_probability_migration_stays_unresolved() {
        let comparison = comparison(0.46, 0.43);

        assert_eq!(
            decide_review(
                &comparison,
                EventContractDirection::Up,
                true,
                true,
                decision_config(),
            )
            .unwrap(),
            ConflictReviewDecisionV1::Unresolved
        );
    }

    #[test]
    fn invalidated_structure_cancels_the_review() {
        let comparison = comparison(0.60, 0.39);

        assert_eq!(
            decide_review(
                &comparison,
                EventContractDirection::Up,
                true,
                false,
                decision_config(),
            )
            .unwrap(),
            ConflictReviewDecisionV1::Cancel
        );
    }

    fn decision_config() -> ConflictDecisionConfigV1 {
        ConflictDecisionConfigV1 {
            formal_min_conservative_probability: 0.55,
            min_probability_gap: 0.08,
            min_reverse_migration: 0.08,
            min_batch_direction_agreement: 0.80,
        }
    }

    fn comparison(before_up: f64, after_up: f64) -> PairedMonteCarloComparisonV1 {
        let before = estimate(before_up);
        let after = estimate(after_up);
        PairedMonteCarloComparisonV1 {
            version: PAIRED_REVIEW_VERSION.to_owned(),
            seed: 99,
            p_up_migration: after_up - before_up,
            p_down_migration: (1.0 - after_up) - (1.0 - before_up),
            before,
            after,
        }
    }

    fn estimate(p_up: f64) -> MonteCarloEstimateV1 {
        let (ci_low, ci_high) = if p_up >= 0.5 {
            (p_up - 0.03, p_up + 0.03)
        } else {
            (p_up - 0.03, p_up + 0.03)
        };
        let mut estimate = MonteCarloEstimateV1::ready(
            99,
            1_000,
            100.0,
            100.0,
            0.60,
            0.30,
            0.10,
            p_up,
            1.0 - p_up,
            ci_low,
            ci_high,
            MonteCarloParameterSnapshotV1::default(),
        )
        .unwrap();
        estimate.p_up_batch_agreement = Some(if p_up > 0.5 { 0.90 } else { 0.10 });
        estimate.p_down_batch_agreement = Some(if p_up < 0.5 { 0.90 } else { 0.10 });
        estimate
    }

    fn input(
        contract_id: &str,
        observed_at_ms: i64,
        buy_qty_10s: f64,
        sell_qty_10s: f64,
        buy_qty_60s: f64,
        sell_qty_60s: f64,
    ) -> crate::crowd_entry::monte_carlo_input::MonteCarloInputV1 {
        let recent_trades = (0..40)
            .map(|index| MonteCarloTradeV1 {
                aggregate_trade_id: index,
                ts_ms: observed_at_ms - 40_000 + index as i64 * 1_000,
                price: 100.0 + ((index % 7) as f64 - 3.0) * 0.02,
                quantity: 1.0 + (index % 3) as f64,
                aggressive_buy: index % 2 == 0,
            })
            .collect();
        build_monte_carlo_input(
            MonteCarloInputObservationV1 {
                contract_id: contract_id.to_owned(),
                observed_at_ms,
                target_ts_ms: observed_at_ms + 600_000,
                window_open_price: 100.0,
                signal_price: 100.0,
                recent_trades,
                aggressive_buy_qty_10s: buy_qty_10s,
                aggressive_sell_qty_10s: sell_qty_10s,
                aggressive_buy_qty_60s: buy_qty_60s,
                aggressive_sell_qty_60s: sell_qty_60s,
                flow_windows: Vec::new(),
                price_change_60s_bps: Some(1.0),
                realized_volatility_60s_bps: Some(2.0),
                realized_volatility_180s_bps: None,
                realized_volatility_600s_bps: Some(6.0),
                visible_bid_depth_qty: 100.0,
                visible_ask_depth_qty: 100.0,
                bid_change_pct_30s: Some(0.0),
                ask_change_pct_30s: Some(0.0),
                oi_change_pct: None,
                oi_is_stale: true,
            },
            20,
        )
        .unwrap()
    }
}
