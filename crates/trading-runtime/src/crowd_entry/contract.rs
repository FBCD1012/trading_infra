use std::collections::{HashMap, HashSet};

use anyhow::{Context, ensure};
use serde::{Deserialize, Serialize};

use crate::crowd_entry::{
    advice::{StructuralAdviceV1, estimate_probability_advice},
    features::ZoneFeaturesV1,
    forecast::{ForecastDirection, ForecastDraft, ForecastId},
    horizon::SignalHorizonV1,
    monte_carlo::{MonteCarloEstimateV1, MonteCarloReadiness},
    probability::CrowdProbabilitiesV1,
};

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct ContractId(String);

impl ContractId {
    pub(crate) fn new(signal_ts_ms: i64, target_ts_ms: i64) -> Self {
        Self(format!(
            "crowd-entry-signal-10m:v1:{signal_ts_ms}:{target_ts_ms}"
        ))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct ContractForecastId(String);

impl ContractForecastId {
    fn new(signal_ts_ms: i64, target_ts_ms: i64) -> Self {
        Self(format!(
            "crowd-entry-contract-v4:{signal_ts_ms}:{target_ts_ms}"
        ))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CandidateEligibilityV1 {
    pub blockers: Vec<String>,
    pub registration_eligible: bool,
}

impl CandidateEligibilityV1 {
    pub fn from_features(features: &ZoneFeaturesV1) -> Self {
        let mut blockers = Vec::new();
        if features.snapshot_age_ms > features.max_snapshot_age_ms {
            blockers.push("snapshot_stale".to_owned());
        }
        if !features.current_price.is_finite() || features.current_price <= 0.0 {
            blockers.push("current_price_invalid".to_owned());
        }
        if !features.inside_zone {
            blockers.push("price_outside_zone".to_owned());
        }
        if !features.trade_flow_available {
            blockers.push("trade_flow_missing".to_owned());
        }
        Self {
            registration_eligible: blockers.is_empty(),
            blockers,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ContractCandidate {
    pub draft: ForecastDraft,
    pub eligibility: CandidateEligibilityV1,
    pub features: ZoneFeaturesV1,
}

impl ContractCandidate {
    pub fn apply_probabilities(
        &mut self,
        probabilities: CrowdProbabilitiesV1,
    ) -> anyhow::Result<()> {
        let direction = probabilities
            .leading_direction()
            .context("crowd probabilities have no leading direction")?;
        self.draft.direction = direction;
        self.draft.forecast_id = ForecastId::new(&self.draft.zone_id, direction);
        self.draft.crowd_probabilities = probabilities;
        Ok(())
    }

    fn apply_probability_decision(
        &mut self,
        probabilities: CrowdProbabilitiesV1,
        direction: ForecastDirection,
    ) {
        self.draft.direction = direction;
        self.draft.forecast_id = ForecastId::new(&self.draft.zone_id, direction);
        self.draft.crowd_probabilities = probabilities;
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct ProbabilityRegistrationV1 {
    pub estimate: MonteCarloEstimateV1,
    pub formal_direction: Option<ForecastDirection>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ContractCandidateBatch {
    pub window_start_ms: i64,
    pub target_ts_ms: i64,
    pub observed_at_ms: i64,
    pub candidates: Vec<ContractCandidate>,
}

impl ContractCandidateBatch {
    pub fn new(candidates: Vec<ContractCandidate>) -> anyhow::Result<Self> {
        let first = candidates
            .first()
            .context("contract candidate batch is empty")?;
        let window_start_ms = first.draft.window_start_ms;
        let target_ts_ms = first.draft.target_ts_ms;
        ensure!(
            target_ts_ms > window_start_ms,
            "contract target must follow its window start"
        );
        ensure!(
            candidates.iter().all(|candidate| {
                candidate.draft.window_start_ms == window_start_ms
                    && candidate.draft.target_ts_ms == target_ts_ms
            }),
            "contract candidate batch crosses fixed windows"
        );
        let observed_at_ms = candidates
            .iter()
            .map(|candidate| candidate.features.observed_at_ms)
            .max()
            .unwrap_or(first.draft.signal_ts_ms);
        Ok(Self {
            window_start_ms,
            target_ts_ms,
            observed_at_ms,
            candidates,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RegisteredContract {
    pub contract_id: ContractId,
    pub forecast_id: ContractForecastId,
    pub signal_ts_ms: i64,
    pub window_start_ms: i64,
    pub target_ts_ms: i64,
    pub entry_price: f64,
    pub primary: ContractCandidate,
    pub resonance: Vec<ContractCandidate>,
    pub initial_conflicts: Vec<ContractCandidate>,
    pub later_resonance: Vec<ContractCandidate>,
    pub later_conflicts: Vec<ContractCandidate>,
    pub advice: StructuralAdviceV1,
    #[serde(default)]
    pub monte_carlo: Option<MonteCarloEstimateV1>,
}

impl RegisteredContract {
    pub fn crowd_direction(&self) -> ForecastDirection {
        self.primary.draft.direction
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum ContractBookUpdate {
    Registered(Box<RegisteredContract>),
    PathResonance {
        contract_id: ContractId,
        candidate: ContractCandidate,
    },
    PathConflict {
        contract_id: ContractId,
        candidate: ContractCandidate,
        first_for_contract: bool,
    },
}

#[derive(Debug)]
struct ContractState {
    registered: RegisteredContract,
    seen_paths: HashSet<(String, ForecastDirection, u64, u64, u64)>,
    conflict_reported: bool,
}

#[derive(Debug, Default)]
pub struct ContractBook {
    states: HashMap<i64, ContractState>,
    registration_count: usize,
}

impl ContractBook {
    /// Path-only observation. A new formal contract can never be created by
    /// raw evidence; it requires `observe_batch_with_monte_carlo`.
    pub fn observe_batch(
        &mut self,
        batch: ContractCandidateBatch,
    ) -> anyhow::Result<Vec<ContractBookUpdate>> {
        let Some(state) = self.states.get_mut(&batch.window_start_ms) else {
            return Ok(Vec::new());
        };
        ensure!(
            state.registered.target_ts_ms == batch.target_ts_ms,
            "existing contract target changed inside one fixed window"
        );
        Ok(observe_paths(state, eligible_candidates(batch)))
    }

    pub fn observe_batch_with_monte_carlo<F>(
        &mut self,
        batch: ContractCandidateBatch,
        build: F,
    ) -> anyhow::Result<Vec<ContractBookUpdate>>
    where
        F: FnOnce(&ContractCandidate) -> anyhow::Result<MonteCarloEstimateV1>,
    {
        self.observe_batch_with_registration_gate(batch, |primary| build(primary).map(Some))
    }

    pub fn observe_batch_with_registration_gate<F>(
        &mut self,
        batch: ContractCandidateBatch,
        build: F,
    ) -> anyhow::Result<Vec<ContractBookUpdate>>
    where
        F: FnOnce(&ContractCandidate) -> anyhow::Result<Option<MonteCarloEstimateV1>>,
    {
        self.observe_batch_with_probability_gate(batch, |primary| {
            build(primary).map(|estimate| {
                estimate.map(|estimate| ProbabilityRegistrationV1 {
                    estimate,
                    formal_direction: None,
                })
            })
        })
    }

    pub fn observe_batch_with_probability_gate<F>(
        &mut self,
        batch: ContractCandidateBatch,
        build: F,
    ) -> anyhow::Result<Vec<ContractBookUpdate>>
    where
        F: FnOnce(&ContractCandidate) -> anyhow::Result<Option<ProbabilityRegistrationV1>>,
    {
        let mut eligible = eligible_candidates(batch.clone());
        if eligible.is_empty() {
            return Ok(Vec::new());
        }
        eligible.sort_by(candidate_order);
        let provisional = eligible.first().context("eligible candidate disappeared")?;
        let Some(registration) = build(provisional)? else {
            return Ok(Vec::new());
        };
        let estimate = registration.estimate;
        if estimate.readiness != MonteCarloReadiness::Ready {
            return Ok(Vec::new());
        }
        let probabilities = CrowdProbabilitiesV1::from_monte_carlo(&estimate)?;
        let direction = registration
            .formal_direction
            .or_else(|| probabilities.leading_direction())
            .context("crowd probabilities have no registration direction")?;
        for candidate in &mut eligible {
            candidate.apply_probability_decision(probabilities, direction);
        }
        if let Some(state) = self.states.get_mut(&batch.window_start_ms) {
            ensure!(
                state.registered.target_ts_ms == batch.target_ts_ms,
                "existing contract target changed inside one fixed window"
            );
            return Ok(observe_paths(state, eligible));
        }
        let primary = eligible.remove(0);
        ensure!(
            batch.window_start_ms == primary.draft.signal_ts_ms,
            "first Crowd Entry registration must start at its exact signal timestamp"
        );
        SignalHorizonV1 {
            signal_ts_ms: primary.draft.signal_ts_ms,
            target_ts_ms: batch.target_ts_ms,
        }
        .validate()?;
        let primary_direction = primary.draft.direction;
        let (resonance, initial_conflicts): (Vec<_>, Vec<_>) = eligible
            .into_iter()
            .partition(|candidate| candidate.draft.direction == primary_direction);
        let contract_id = ContractId::new(primary.draft.signal_ts_ms, batch.target_ts_ms);
        let forecast_id = ContractForecastId::new(primary.draft.signal_ts_ms, batch.target_ts_ms);
        let mut advice =
            estimate_probability_advice(&primary.draft, &primary.features, &estimate, 0.55)?;
        advice.forecast_id = forecast_id.as_str().to_owned();
        let mut seen_paths = HashSet::new();
        for candidate in std::iter::once(&primary)
            .chain(resonance.iter())
            .chain(initial_conflicts.iter())
        {
            seen_paths.insert(path_key(candidate));
        }
        let registered = RegisteredContract {
            contract_id,
            forecast_id,
            signal_ts_ms: primary.draft.signal_ts_ms,
            window_start_ms: batch.window_start_ms,
            target_ts_ms: batch.target_ts_ms,
            entry_price: primary.draft.entry_price,
            primary,
            resonance,
            initial_conflicts,
            later_resonance: Vec::new(),
            later_conflicts: Vec::new(),
            advice,
            monte_carlo: Some(estimate),
        };
        let update = ContractBookUpdate::Registered(Box::new(registered.clone()));
        self.states.insert(
            batch.window_start_ms,
            ContractState {
                conflict_reported: !registered.initial_conflicts.is_empty(),
                seen_paths,
                registered,
            },
        );
        self.registration_count += 1;
        Ok(vec![update])
    }

    pub fn get(&self, window_start_ms: i64) -> Option<&RegisteredContract> {
        self.states
            .get(&window_start_ms)
            .map(|state| &state.registered)
    }

    pub fn registration_count(&self) -> usize {
        self.registration_count
    }
}

fn eligible_candidates(batch: ContractCandidateBatch) -> Vec<ContractCandidate> {
    batch
        .candidates
        .into_iter()
        .filter(|candidate| candidate.eligibility.registration_eligible)
        .collect()
}

fn candidate_order(left: &ContractCandidate, right: &ContractCandidate) -> std::cmp::Ordering {
    left.features
        .zone_distance_bps
        .abs()
        .total_cmp(&right.features.zone_distance_bps.abs())
        .then_with(|| {
            left.draft
                .zone_id
                .as_str()
                .cmp(right.draft.zone_id.as_str())
        })
}

fn path_key(candidate: &ContractCandidate) -> (String, ForecastDirection, u64, u64, u64) {
    let p = candidate.draft.crowd_probabilities;
    (
        candidate.draft.zone_id.as_str().to_owned(),
        candidate.draft.direction,
        p.p_long.to_bits(),
        p.p_short.to_bits(),
        p.p_inactive.to_bits(),
    )
}

fn observe_paths(
    state: &mut ContractState,
    candidates: Vec<ContractCandidate>,
) -> Vec<ContractBookUpdate> {
    let mut updates = Vec::new();
    for candidate in candidates {
        if !state.seen_paths.insert(path_key(&candidate)) {
            continue;
        }
        if candidate.draft.direction == state.registered.crowd_direction() {
            state.registered.later_resonance.push(candidate.clone());
            updates.push(ContractBookUpdate::PathResonance {
                contract_id: state.registered.contract_id.clone(),
                candidate,
            });
        } else {
            let first_for_contract = !state.conflict_reported;
            state.conflict_reported = true;
            state.registered.later_conflicts.push(candidate.clone());
            updates.push(ContractBookUpdate::PathConflict {
                contract_id: state.registered.contract_id.clone(),
                candidate,
                first_for_contract,
            });
        }
    }
    updates
}

#[cfg(test)]
mod tests {
    use super::{
        CandidateEligibilityV1, ContractBook, ContractBookUpdate, ContractCandidate,
        ContractCandidateBatch,
    };
    use crate::crowd_entry::{
        features::ZoneFeaturesV1,
        forecast::{ForecastDirection, ForecastDraft, ForecastId, ZoneBand, ZoneId, ZoneSource},
        monte_carlo::{MonteCarloEstimateV1, MonteCarloParameterSnapshotV1},
        probability::CrowdProbabilitiesV1,
    };
    use crate::liquidity::domain::types::DepthPressure;

    fn candidate(direction: ForecastDirection, observed_at_ms: i64) -> ContractCandidate {
        let zone = ZoneBand::normalized(100_000.0, 5.0).unwrap();
        let zone_id = ZoneId::new(observed_at_ms, zone, ZoneSource::Round).unwrap();
        let probabilities = match direction {
            ForecastDirection::Long => CrowdProbabilitiesV1::new(0.7, 0.2, 0.1).unwrap(),
            ForecastDirection::Short => CrowdProbabilitiesV1::new(0.2, 0.7, 0.1).unwrap(),
        };
        let features = ZoneFeaturesV1 {
            observed_at_ms,
            snapshot_age_ms: 0,
            max_snapshot_age_ms: 2_000,
            remaining_window_ms: 600_000,
            current_price: 100_000.0,
            zone_distance_bps: 0.0,
            inside_zone: true,
            trade_flow_available: true,
            aggressive_buy_acceleration: Some(2.0),
            aggressive_sell_acceleration: Some(0.5),
            cvd_delta_60s: Some(1.0),
            price_change_60s_bps: Some(1.0),
            oi_change_pct: None,
            oi_age_ms: None,
            oi_is_stale: true,
            bid_change_pct_30s: Some(1.0),
            ask_change_pct_30s: Some(-1.0),
            depth_pressure: DepthPressure::BuyStrengthening,
        };
        ContractCandidate {
            draft: ForecastDraft {
                forecast_id: ForecastId::new(&zone_id, direction),
                zone_id,
                zone,
                sources: vec![ZoneSource::Round],
                direction,
                crowd_probabilities: probabilities,
                signal_ts_ms: observed_at_ms,
                window_start_ms: observed_at_ms,
                target_ts_ms: observed_at_ms + 600_000,
                entry_price: 100_000.0,
            },
            eligibility: CandidateEligibilityV1::from_features(&features),
            features,
        }
    }

    fn estimate() -> MonteCarloEstimateV1 {
        MonteCarloEstimateV1::ready(
            7,
            1_000,
            100_000.0,
            100_000.0,
            0.72,
            0.18,
            0.10,
            0.61,
            0.39,
            0.58,
            0.64,
            MonteCarloParameterSnapshotV1::default(),
        )
        .unwrap()
    }

    #[test]
    fn raw_candidate_cannot_register_without_probability_gate() {
        let candidate = candidate(ForecastDirection::Long, 1_000);
        let mut book = ContractBook::default();
        let updates = book
            .observe_batch(ContractCandidateBatch::new(vec![candidate]).unwrap())
            .unwrap();
        assert!(updates.is_empty());
    }

    #[test]
    fn ready_probability_registers_once_and_freezes_horizon() {
        let candidate = candidate(ForecastDirection::Short, 1_000);
        let mut book = ContractBook::default();
        let updates = book
            .observe_batch_with_monte_carlo(
                ContractCandidateBatch::new(vec![candidate]).unwrap(),
                |_| Ok(estimate()),
            )
            .unwrap();
        let ContractBookUpdate::Registered(registered) = &updates[0] else {
            panic!("expected registration")
        };
        assert_eq!(registered.crowd_direction(), ForecastDirection::Long);
        assert_eq!(registered.target_ts_ms - registered.signal_ts_ms, 600_000);
        assert_eq!(book.registration_count(), 1);
    }

    #[test]
    fn paired_review_can_freeze_original_direction_despite_latest_opposite_distribution() {
        let candidate = candidate(ForecastDirection::Long, 1_000);
        let mut opposite_estimate = estimate();
        opposite_estimate.p_crowd_long = Some(0.18);
        opposite_estimate.p_crowd_short = Some(0.72);
        let mut book = ContractBook::default();

        let updates = book
            .observe_batch_with_probability_gate(
                ContractCandidateBatch::new(vec![candidate]).unwrap(),
                |_| {
                    Ok(Some(super::ProbabilityRegistrationV1 {
                        estimate: opposite_estimate,
                        formal_direction: Some(ForecastDirection::Long),
                    }))
                },
            )
            .unwrap();

        let ContractBookUpdate::Registered(registered) = &updates[0] else {
            panic!("expected formal registration")
        };
        assert_eq!(registered.crowd_direction(), ForecastDirection::Long);
        assert_eq!(registered.primary.draft.crowd_probabilities.p_short, 0.72);
    }
}
