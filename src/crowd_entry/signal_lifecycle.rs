use anyhow::ensure;
use serde::{Deserialize, Serialize};

use crate::crowd_entry::{
    advice::EventContractDirection,
    conflict_review::ConflictReviewDecisionV1,
    forecast::ForecastDirection,
    horizon::SignalHorizonV1,
    probability::{CrowdProbabilitiesV1, ProbabilityDisposition},
};

pub const SIGNAL_LIFECYCLE_VERSION: &str = "crowd_entry_signal_lifecycle.v1";

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct SignalLifecycleConfigV1 {
    pub candidate_min_crowd_probability: f64,
    pub formal_min_conservative_probability: f64,
    pub min_probability_gap: f64,
    pub min_batch_direction_agreement: f64,
}

impl SignalLifecycleConfigV1 {
    fn validate(self) -> anyhow::Result<Self> {
        for probability in [
            self.candidate_min_crowd_probability,
            self.formal_min_conservative_probability,
            self.min_probability_gap,
            self.min_batch_direction_agreement,
        ] {
            ensure!(
                probability.is_finite() && (0.0..=1.0).contains(&probability),
                "invalid signal lifecycle probability boundary"
            );
        }
        ensure!(
            self.candidate_min_crowd_probability >= 0.5,
            "candidate probability boundary must be at least 0.5"
        );
        ensure!(
            self.formal_min_conservative_probability >= 0.5,
            "formal probability boundary must be at least 0.5"
        );
        Ok(self)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ProbabilityObservationV1 {
    pub observation_id: String,
    pub observed_at_ms: i64,
    pub entry_price: f64,
    pub crowd_probabilities: CrowdProbabilitiesV1,
    pub p_up: f64,
    pub p_down: f64,
    pub p_up_conservative: f64,
    pub p_down_conservative: f64,
    pub p_up_batch_agreement: f64,
    pub p_down_batch_agreement: f64,
    pub market_transmission: bool,
    pub data_ready: bool,
    pub structure_valid: bool,
    pub opposite_event_id: Option<String>,
}

impl ProbabilityObservationV1 {
    fn validate(&self) -> anyhow::Result<()> {
        ensure!(
            !self.observation_id.trim().is_empty(),
            "probability observation id is empty"
        );
        ensure!(
            self.observed_at_ms >= 0,
            "observation timestamp is negative"
        );
        ensure!(
            self.entry_price.is_finite() && self.entry_price > 0.0,
            "observation entry price is invalid"
        );
        for probability in [
            self.p_up,
            self.p_down,
            self.p_up_conservative,
            self.p_down_conservative,
            self.p_up_batch_agreement,
            self.p_down_batch_agreement,
        ] {
            ensure!(
                probability.is_finite() && (0.0..=1.0).contains(&probability),
                "invalid lifecycle observation probability"
            );
        }
        ensure!(
            (self.p_up + self.p_down - 1.0).abs() <= 1e-9,
            "UP/DOWN observation probabilities must sum to one"
        );
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CandidateStateV1 {
    pub candidate_id: String,
    pub crowd_direction: ForecastDirection,
    pub initial: ProbabilityObservationV1,
    pub latest: ProbabilityObservationV1,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HeldCandidateStateV1 {
    pub candidate: CandidateStateV1,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConflictReviewRequestV1 {
    pub candidate_id: String,
    pub reverse_event_id: String,
    pub observed_at_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ConflictReviewStateV1 {
    pub candidate: CandidateStateV1,
    pub request: ConflictReviewRequestV1,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FormalSignalV1 {
    pub lifecycle_version: String,
    pub signal_id: String,
    pub candidate_id: String,
    pub crowd_direction: ForecastDirection,
    pub recommended_direction: EventContractDirection,
    pub signal_ts_ms: i64,
    pub target_ts_ms: i64,
    pub entry_price: f64,
    pub probabilities: ProbabilityObservationV1,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CancelledCandidateV1 {
    pub candidate_id: String,
    pub reason: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SettledSignalV1 {
    pub signal_id: String,
    pub settlement_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SettlementHandoffV1 {
    pub signal_id: String,
    pub target_ts_ms: i64,
    pub handed_off_at_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PathLifecycleEventV1 {
    pub signal_id: String,
    pub reverse_event_id: String,
    pub observed_at_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum LifecycleStateV1 {
    Idle,
    Candidate(CandidateStateV1),
    ConflictReview(ConflictReviewStateV1),
    DataHold(HeldCandidateStateV1),
    FormalFrozen(FormalSignalV1),
    Cancelled(CancelledCandidateV1),
    Settled(SettledSignalV1),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum LifecycleUpdate {
    None,
    CandidateCreated(CandidateStateV1),
    CandidateUpdated(CandidateStateV1),
    ConflictReviewRequested(ConflictReviewRequestV1),
    DataHeld,
    DataRecovered,
    CandidateCancelled {
        candidate_id: String,
        reason: String,
    },
    FormalReleased(FormalSignalV1),
    PathEvent(PathLifecycleEventV1),
    SettlementHandedOff(SettlementHandoffV1),
    Settled(SettledSignalV1),
}

#[derive(Debug, Clone)]
pub struct SignalLifecycleEngine {
    config: SignalLifecycleConfigV1,
    state: LifecycleStateV1,
}

impl SignalLifecycleEngine {
    pub fn new(config: SignalLifecycleConfigV1) -> anyhow::Result<Self> {
        Ok(Self {
            config: config.validate()?,
            state: LifecycleStateV1::Idle,
        })
    }

    pub fn from_state(
        config: SignalLifecycleConfigV1,
        state: LifecycleStateV1,
    ) -> anyhow::Result<Self> {
        match &state {
            LifecycleStateV1::Candidate(candidate) => {
                candidate.initial.validate()?;
                candidate.latest.validate()?;
            }
            LifecycleStateV1::ConflictReview(review) => {
                review.candidate.initial.validate()?;
                review.candidate.latest.validate()?;
            }
            LifecycleStateV1::DataHold(held) => {
                held.candidate.initial.validate()?;
                held.candidate.latest.validate()?;
            }
            LifecycleStateV1::FormalFrozen(signal) => {
                signal.probabilities.validate()?;
                SignalHorizonV1 {
                    signal_ts_ms: signal.signal_ts_ms,
                    target_ts_ms: signal.target_ts_ms,
                }
                .validate()?;
            }
            LifecycleStateV1::Idle
            | LifecycleStateV1::Cancelled(_)
            | LifecycleStateV1::Settled(_) => {}
        }
        Ok(Self {
            config: config.validate()?,
            state,
        })
    }

    pub fn state(&self) -> &LifecycleStateV1 {
        &self.state
    }

    pub fn formal_signal(&self) -> Option<&FormalSignalV1> {
        match &self.state {
            LifecycleStateV1::FormalFrozen(signal) => Some(signal),
            _ => None,
        }
    }

    pub fn settle(&mut self, settlement_id: impl Into<String>) -> anyhow::Result<LifecycleUpdate> {
        let settlement_id = settlement_id.into();
        ensure!(
            !settlement_id.trim().is_empty(),
            "Crowd Entry settlement ID is empty"
        );
        let LifecycleStateV1::FormalFrozen(signal) = self.state.clone() else {
            anyhow::bail!("no frozen Crowd Entry signal is active");
        };
        let settled = SettledSignalV1 {
            signal_id: signal.signal_id,
            settlement_id,
        };
        self.state = LifecycleStateV1::Settled(settled.clone());
        Ok(LifecycleUpdate::Settled(settled))
    }

    pub fn handoff_to_settlement(
        &mut self,
        observed_at_ms: i64,
    ) -> anyhow::Result<LifecycleUpdate> {
        let LifecycleStateV1::FormalFrozen(signal) = self.state.clone() else {
            anyhow::bail!("no frozen Crowd Entry signal is active");
        };
        ensure!(
            observed_at_ms >= signal.target_ts_ms,
            "cannot hand off a Crowd Entry signal before its target"
        );
        let handoff = SettlementHandoffV1 {
            signal_id: signal.signal_id,
            target_ts_ms: signal.target_ts_ms,
            handed_off_at_ms: observed_at_ms,
        };
        self.state = LifecycleStateV1::Idle;
        Ok(LifecycleUpdate::SettlementHandedOff(handoff))
    }

    pub fn observe(
        &mut self,
        observation: ProbabilityObservationV1,
    ) -> anyhow::Result<LifecycleUpdate> {
        observation.validate()?;
        match self.state.clone() {
            LifecycleStateV1::Idle | LifecycleStateV1::Cancelled(_) => {
                self.observe_idle(observation)
            }
            LifecycleStateV1::Candidate(candidate) => {
                self.observe_candidate(candidate, observation)
            }
            LifecycleStateV1::DataHold(held) => self.observe_held(held.candidate, observation),
            LifecycleStateV1::ConflictReview(_) => Ok(LifecycleUpdate::None),
            LifecycleStateV1::FormalFrozen(signal) => {
                if let Some(reverse_event_id) = observation.opposite_event_id {
                    Ok(LifecycleUpdate::PathEvent(PathLifecycleEventV1 {
                        signal_id: signal.signal_id,
                        reverse_event_id,
                        observed_at_ms: observation.observed_at_ms,
                    }))
                } else {
                    Ok(LifecycleUpdate::None)
                }
            }
            LifecycleStateV1::Settled(_) => self.observe_idle(observation),
        }
    }

    pub fn resolve_conflict(
        &mut self,
        decision: ConflictReviewDecisionV1,
        mut observation: ProbabilityObservationV1,
    ) -> anyhow::Result<LifecycleUpdate> {
        observation.validate()?;
        let LifecycleStateV1::ConflictReview(review) = self.state.clone() else {
            anyhow::bail!("no Crowd Entry conflict review is active");
        };
        observation.opposite_event_id = None;
        match decision {
            ConflictReviewDecisionV1::AcceptOriginal(direction) => {
                self.release(review.candidate, observation, direction)
            }
            ConflictReviewDecisionV1::AcceptOpposite(direction) => {
                let mut candidate = review.candidate;
                candidate.crowd_direction = self
                    .candidate_direction(&observation)?
                    .ok_or_else(|| anyhow::anyhow!("opposite review has no crowd direction"))?;
                self.release(candidate, observation, direction)
            }
            ConflictReviewDecisionV1::Unresolved => {
                let mut candidate = review.candidate;
                candidate.latest = observation;
                self.state = LifecycleStateV1::Candidate(candidate.clone());
                Ok(LifecycleUpdate::CandidateUpdated(candidate))
            }
            ConflictReviewDecisionV1::Cancel => {
                let candidate_id = review.candidate.candidate_id;
                let reason = "conflict_review_cancelled".to_owned();
                self.state = LifecycleStateV1::Cancelled(CancelledCandidateV1 {
                    candidate_id: candidate_id.clone(),
                    reason: reason.clone(),
                });
                Ok(LifecycleUpdate::CandidateCancelled {
                    candidate_id,
                    reason,
                })
            }
        }
    }

    fn observe_idle(
        &mut self,
        observation: ProbabilityObservationV1,
    ) -> anyhow::Result<LifecycleUpdate> {
        if !observation.data_ready || !observation.structure_valid {
            return Ok(LifecycleUpdate::None);
        }
        let Some(crowd_direction) = self.candidate_direction(&observation)? else {
            return Ok(LifecycleUpdate::None);
        };
        let candidate = CandidateStateV1 {
            candidate_id: format!("crowd-entry-candidate:{}", observation.observation_id),
            crowd_direction,
            initial: observation.clone(),
            latest: observation.clone(),
        };
        if let Some(recommended_direction) = self.formal_direction(&observation) {
            return self.release(candidate, observation, recommended_direction);
        }
        self.state = LifecycleStateV1::Candidate(candidate.clone());
        Ok(LifecycleUpdate::CandidateCreated(candidate))
    }

    fn observe_candidate(
        &mut self,
        mut candidate: CandidateStateV1,
        observation: ProbabilityObservationV1,
    ) -> anyhow::Result<LifecycleUpdate> {
        if candidate_horizon_expired(&candidate, observation.observed_at_ms)? {
            self.state = LifecycleStateV1::Idle;
            return self.observe_idle(observation);
        }
        if !observation.structure_valid {
            let reason = "market_structure_invalid".to_owned();
            let candidate_id = candidate.candidate_id;
            self.state = LifecycleStateV1::Cancelled(CancelledCandidateV1 {
                candidate_id: candidate_id.clone(),
                reason: reason.clone(),
            });
            return Ok(LifecycleUpdate::CandidateCancelled {
                candidate_id,
                reason,
            });
        }
        if !observation.data_ready {
            candidate.latest = observation;
            self.state = LifecycleStateV1::DataHold(HeldCandidateStateV1 { candidate });
            return Ok(LifecycleUpdate::DataHeld);
        }
        if let Some(reverse_event_id) = observation.opposite_event_id.clone() {
            candidate.latest = observation.clone();
            let request = ConflictReviewRequestV1 {
                candidate_id: candidate.candidate_id.clone(),
                reverse_event_id,
                observed_at_ms: observation.observed_at_ms,
            };
            self.state = LifecycleStateV1::ConflictReview(ConflictReviewStateV1 {
                candidate,
                request: request.clone(),
            });
            return Ok(LifecycleUpdate::ConflictReviewRequested(request));
        }
        candidate.latest = observation.clone();
        if let Some(recommended_direction) = self.formal_direction(&observation) {
            return self.release(candidate, observation, recommended_direction);
        }
        self.state = LifecycleStateV1::Candidate(candidate.clone());
        Ok(LifecycleUpdate::CandidateUpdated(candidate))
    }

    fn observe_held(
        &mut self,
        mut candidate: CandidateStateV1,
        observation: ProbabilityObservationV1,
    ) -> anyhow::Result<LifecycleUpdate> {
        if candidate_horizon_expired(&candidate, observation.observed_at_ms)? {
            self.state = LifecycleStateV1::Idle;
            return self.observe_idle(observation);
        }
        if !observation.data_ready {
            candidate.latest = observation;
            self.state = LifecycleStateV1::DataHold(HeldCandidateStateV1 { candidate });
            return Ok(LifecycleUpdate::None);
        }
        candidate.latest = observation;
        self.state = LifecycleStateV1::Candidate(candidate);
        Ok(LifecycleUpdate::DataRecovered)
    }

    fn candidate_direction(
        &self,
        observation: &ProbabilityObservationV1,
    ) -> anyhow::Result<Option<ForecastDirection>> {
        Ok(
            match observation.crowd_probabilities.decide(
                self.config.candidate_min_crowd_probability,
                self.config.min_probability_gap,
            )? {
                ProbabilityDisposition::Long => Some(ForecastDirection::Long),
                ProbabilityDisposition::Short => Some(ForecastDirection::Short),
                ProbabilityDisposition::Unresolved => None,
            },
        )
    }

    fn formal_direction(
        &self,
        observation: &ProbabilityObservationV1,
    ) -> Option<EventContractDirection> {
        if !observation.market_transmission {
            return None;
        }
        let gap = (observation.p_up - observation.p_down).abs();
        if gap < self.config.min_probability_gap {
            return None;
        }
        if observation.p_up_conservative >= self.config.formal_min_conservative_probability
            && observation.p_up_batch_agreement >= self.config.min_batch_direction_agreement
        {
            Some(EventContractDirection::Up)
        } else if observation.p_down_conservative >= self.config.formal_min_conservative_probability
            && observation.p_down_batch_agreement >= self.config.min_batch_direction_agreement
        {
            Some(EventContractDirection::Down)
        } else {
            None
        }
    }

    fn release(
        &mut self,
        candidate: CandidateStateV1,
        observation: ProbabilityObservationV1,
        recommended_direction: EventContractDirection,
    ) -> anyhow::Result<LifecycleUpdate> {
        let horizon = SignalHorizonV1::from_signal(observation.observed_at_ms)?;
        let signal = FormalSignalV1 {
            lifecycle_version: SIGNAL_LIFECYCLE_VERSION.to_owned(),
            signal_id: format!(
                "crowd-entry-formal:v1:{}:{}",
                horizon.signal_ts_ms, horizon.target_ts_ms
            ),
            candidate_id: candidate.candidate_id,
            crowd_direction: candidate.crowd_direction,
            recommended_direction,
            signal_ts_ms: horizon.signal_ts_ms,
            target_ts_ms: horizon.target_ts_ms,
            entry_price: observation.entry_price,
            probabilities: observation,
        };
        self.state = LifecycleStateV1::FormalFrozen(signal.clone());
        Ok(LifecycleUpdate::FormalReleased(signal))
    }
}

fn candidate_horizon_expired(
    candidate: &CandidateStateV1,
    observed_at_ms: i64,
) -> anyhow::Result<bool> {
    Ok(observed_at_ms
        >= SignalHorizonV1::from_signal(candidate.initial.observed_at_ms)?.target_ts_ms)
}

#[cfg(test)]
mod tests {
    use super::{
        LifecycleStateV1, LifecycleUpdate, ProbabilityObservationV1, SignalLifecycleConfigV1,
        SignalLifecycleEngine,
    };
    use crate::crowd_entry::{
        advice::EventContractDirection, conflict_review::ConflictReviewDecisionV1,
        forecast::ForecastDirection, probability::CrowdProbabilitiesV1,
    };

    fn config() -> SignalLifecycleConfigV1 {
        SignalLifecycleConfigV1 {
            candidate_min_crowd_probability: 0.55,
            formal_min_conservative_probability: 0.55,
            min_probability_gap: 0.08,
            min_batch_direction_agreement: 0.80,
        }
    }

    fn observation(observed_at_ms: i64) -> ProbabilityObservationV1 {
        ProbabilityObservationV1 {
            observation_id: format!("observation-{observed_at_ms}"),
            observed_at_ms,
            entry_price: 63_420.5,
            crowd_probabilities: CrowdProbabilitiesV1::new(0.64, 0.24, 0.12).unwrap(),
            p_up: 0.59,
            p_down: 0.41,
            p_up_conservative: 0.56,
            p_down_conservative: 0.38,
            p_up_batch_agreement: 0.90,
            p_down_batch_agreement: 0.10,
            market_transmission: true,
            data_ready: true,
            structure_valid: true,
            opposite_event_id: None,
        }
    }

    #[test]
    fn decisive_candidate_releases_without_waiting() {
        let mut engine = SignalLifecycleEngine::new(config()).unwrap();

        let update = engine.observe(observation(1_000)).unwrap();

        let LifecycleUpdate::FormalReleased(signal) = update else {
            panic!("expected immediate formal release");
        };
        assert_eq!(signal.crowd_direction, ForecastDirection::Long);
        assert_eq!(signal.recommended_direction, EventContractDirection::Up);
        assert_eq!(signal.signal_ts_ms, 1_000);
        assert_eq!(signal.target_ts_ms, 601_000);
    }

    #[test]
    fn unresolved_candidate_may_cancel_without_a_signal() {
        let mut engine = SignalLifecycleEngine::new(config()).unwrap();
        let mut unresolved = observation(1_000);
        unresolved.p_up_conservative = 0.51;
        unresolved.p_up_batch_agreement = 0.60;
        assert!(matches!(
            engine.observe(unresolved).unwrap(),
            LifecycleUpdate::CandidateCreated(_)
        ));

        let mut invalid = observation(2_000);
        invalid.structure_valid = false;
        assert!(matches!(
            engine.observe(invalid).unwrap(),
            LifecycleUpdate::CandidateCancelled { .. }
        ));
        assert!(engine.formal_signal().is_none());
    }

    #[test]
    fn elapsed_time_without_market_change_does_not_release_candidate() {
        let mut engine = SignalLifecycleEngine::new(config()).unwrap();
        let mut unresolved = observation(1_000);
        unresolved.p_up_conservative = 0.51;
        unresolved.p_up_batch_agreement = 0.60;
        engine.observe(unresolved.clone()).unwrap();

        unresolved.observed_at_ms = 301_000;
        unresolved.observation_id = "same-market-later".to_owned();
        let update = engine.observe(unresolved).unwrap();

        assert!(matches!(update, LifecycleUpdate::CandidateUpdated(_)));
        assert!(matches!(engine.state(), LifecycleStateV1::Candidate(_)));
    }

    #[test]
    fn unresolved_candidate_expires_after_its_ten_minute_horizon() {
        let mut engine = SignalLifecycleEngine::new(config()).unwrap();
        let mut unresolved = observation(1_000);
        unresolved.p_up_conservative = 0.51;
        unresolved.p_up_batch_agreement = 0.60;
        let LifecycleUpdate::CandidateCreated(first) = engine.observe(unresolved).unwrap() else {
            panic!("expected first candidate");
        };

        let mut next_window = observation(601_000);
        next_window.observation_id = "next-window".to_owned();
        next_window.p_up_conservative = 0.51;
        next_window.p_up_batch_agreement = 0.60;
        let LifecycleUpdate::CandidateCreated(second) = engine.observe(next_window).unwrap() else {
            panic!("expired candidate should be replaced");
        };

        assert_ne!(second.candidate_id, first.candidate_id);
        assert_eq!(second.initial.observed_at_ms, 601_000);
    }

    #[test]
    fn data_hold_preserves_the_unresolved_candidate() {
        let mut engine = SignalLifecycleEngine::new(config()).unwrap();
        let mut unresolved = observation(1_000);
        unresolved.p_up_conservative = 0.51;
        unresolved.p_up_batch_agreement = 0.60;
        engine.observe(unresolved.clone()).unwrap();

        unresolved.observed_at_ms = 2_000;
        unresolved.data_ready = false;
        assert_eq!(
            engine.observe(unresolved).unwrap(),
            LifecycleUpdate::DataHeld
        );
        assert!(matches!(engine.state(), LifecycleStateV1::DataHold(_)));
    }

    #[test]
    fn opposite_event_requests_review_before_formal_release() {
        let mut engine = SignalLifecycleEngine::new(config()).unwrap();
        let mut unresolved = observation(1_000);
        unresolved.p_up_conservative = 0.51;
        unresolved.p_up_batch_agreement = 0.60;
        engine.observe(unresolved.clone()).unwrap();

        unresolved.observed_at_ms = 2_000;
        unresolved.opposite_event_id = Some("reverse-1".to_owned());
        let update = engine.observe(unresolved).unwrap();

        let LifecycleUpdate::ConflictReviewRequested(request) = update else {
            panic!("expected conflict review");
        };
        assert_eq!(request.reverse_event_id, "reverse-1");
        assert!(matches!(
            engine.state(),
            LifecycleStateV1::ConflictReview(_)
        ));
    }

    #[test]
    fn later_conflict_cannot_mutate_a_formal_signal() {
        let mut engine = SignalLifecycleEngine::new(config()).unwrap();
        engine.observe(observation(1_000)).unwrap();
        let before = engine.formal_signal().cloned();
        let mut opposite = observation(2_000);
        opposite.opposite_event_id = Some("late-reverse".to_owned());

        assert!(matches!(
            engine.observe(opposite).unwrap(),
            LifecycleUpdate::PathEvent(_)
        ));
        assert_eq!(engine.formal_signal(), before.as_ref());
    }

    #[test]
    fn accepted_opposite_review_releases_from_the_review_timestamp() {
        let mut engine = SignalLifecycleEngine::new(config()).unwrap();
        let mut unresolved = observation(1_000);
        unresolved.p_up_conservative = 0.51;
        unresolved.p_up_batch_agreement = 0.60;
        engine.observe(unresolved.clone()).unwrap();
        unresolved.observed_at_ms = 2_000;
        unresolved.opposite_event_id = Some("reverse-1".to_owned());
        engine.observe(unresolved).unwrap();

        let mut reviewed = observation(3_000);
        reviewed.crowd_probabilities = CrowdProbabilitiesV1::new(0.25, 0.65, 0.10).unwrap();
        reviewed.p_up = 0.39;
        reviewed.p_down = 0.61;
        reviewed.p_up_conservative = 0.36;
        reviewed.p_down_conservative = 0.58;
        reviewed.p_up_batch_agreement = 0.10;
        reviewed.p_down_batch_agreement = 0.90;

        let update = engine
            .resolve_conflict(
                ConflictReviewDecisionV1::AcceptOpposite(EventContractDirection::Down),
                reviewed,
            )
            .unwrap();

        let LifecycleUpdate::FormalReleased(signal) = update else {
            panic!("expected formal release after review");
        };
        assert_eq!(signal.recommended_direction, EventContractDirection::Down);
        assert_eq!(signal.signal_ts_ms, 3_000);
        assert_eq!(signal.target_ts_ms, 603_000);
    }

    #[test]
    fn restored_formal_state_preserves_the_original_signal() {
        let mut engine = SignalLifecycleEngine::new(config()).unwrap();
        engine.observe(observation(1_000)).unwrap();
        let frozen = engine.state().clone();

        let restored = SignalLifecycleEngine::from_state(config(), frozen).unwrap();

        assert_eq!(restored.formal_signal(), engine.formal_signal());
    }

    #[test]
    fn settled_signal_rearms_on_the_next_observation() {
        let mut engine = SignalLifecycleEngine::new(config()).unwrap();
        let LifecycleUpdate::FormalReleased(first) = engine.observe(observation(1_000)).unwrap()
        else {
            panic!("expected first formal release");
        };

        let settlement = engine.settle("settlement-1").unwrap();

        assert_eq!(
            settlement,
            LifecycleUpdate::Settled(super::SettledSignalV1 {
                signal_id: first.signal_id.clone(),
                settlement_id: "settlement-1".to_owned(),
            })
        );
        assert!(matches!(engine.state(), LifecycleStateV1::Settled(_)));

        let LifecycleUpdate::FormalReleased(second) = engine.observe(observation(700_000)).unwrap()
        else {
            panic!("expected a new formal release after settlement");
        };
        assert_ne!(second.signal_id, first.signal_id);
        assert_eq!(second.signal_ts_ms, 700_000);
    }

    #[test]
    fn frozen_signal_cannot_handoff_before_its_target() {
        let mut engine = SignalLifecycleEngine::new(config()).unwrap();
        let LifecycleUpdate::FormalReleased(signal) = engine.observe(observation(1_000)).unwrap()
        else {
            panic!("expected formal release");
        };

        let error = engine
            .handoff_to_settlement(signal.target_ts_ms - 1)
            .unwrap_err();

        assert!(error.to_string().contains("before its target"));
        assert!(matches!(engine.state(), LifecycleStateV1::FormalFrozen(_)));
    }

    #[test]
    fn target_handoff_rearms_discovery_without_claiming_settlement() {
        let mut engine = SignalLifecycleEngine::new(config()).unwrap();
        let LifecycleUpdate::FormalReleased(first) = engine.observe(observation(1_000)).unwrap()
        else {
            panic!("expected first formal release");
        };

        let handoff = engine.handoff_to_settlement(first.target_ts_ms).unwrap();

        assert!(matches!(handoff, LifecycleUpdate::SettlementHandedOff(_)));
        assert!(matches!(engine.state(), LifecycleStateV1::Idle));
        let LifecycleUpdate::FormalReleased(second) =
            engine.observe(observation(first.target_ts_ms + 1)).unwrap()
        else {
            panic!("expected a new formal release after handoff");
        };
        assert_ne!(second.signal_id, first.signal_id);
    }
}
