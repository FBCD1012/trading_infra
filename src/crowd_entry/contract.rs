use std::collections::{HashMap, HashSet};

use anyhow::{Context, ensure};
use serde::{Deserialize, Serialize};

use crate::crowd_entry::{
    advice::{StructuralAdviceV1, estimate_structural_advice_v2},
    features::ZoneFeaturesV1,
    forecast::{ForecastDirection, ForecastDraft},
    horizon::SignalHorizonV1,
    intensity::IntentAssessment,
    monte_carlo::{MonteCarloEstimateV1, MonteCarloReadiness},
};

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct ContractId(String);

impl ContractId {
    fn new(signal_ts_ms: i64, target_ts_ms: i64) -> Self {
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
            "crowd-entry-contract-v3:{signal_ts_ms}:{target_ts_ms}"
        ))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ContractCandidate {
    pub draft: ForecastDraft,
    pub assessment: IntentAssessment,
    pub features: ZoneFeaturesV1,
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
    seen_paths: HashSet<(String, ForecastDirection, u8, u8)>,
    conflict_reported: bool,
}

#[derive(Debug, Default)]
pub struct ContractBook {
    states: HashMap<i64, ContractState>,
    registration_count: usize,
}

impl ContractBook {
    pub fn observe_batch(
        &mut self,
        batch: ContractCandidateBatch,
    ) -> anyhow::Result<Vec<ContractBookUpdate>> {
        self.observe_batch_with_optional_monte_carlo(batch, false, |_| Ok(None))
    }

    pub fn observe_batch_with_monte_carlo<F>(
        &mut self,
        batch: ContractCandidateBatch,
        build: F,
    ) -> anyhow::Result<Vec<ContractBookUpdate>>
    where
        F: FnOnce(&ContractCandidate) -> anyhow::Result<MonteCarloEstimateV1>,
    {
        self.observe_batch_with_optional_monte_carlo(batch, true, |primary| {
            build(primary).map(Some)
        })
    }

    pub fn observe_batch_with_registration_gate<F>(
        &mut self,
        batch: ContractCandidateBatch,
        build: F,
    ) -> anyhow::Result<Vec<ContractBookUpdate>>
    where
        F: FnOnce(&ContractCandidate) -> anyhow::Result<Option<MonteCarloEstimateV1>>,
    {
        self.observe_batch_with_optional_monte_carlo(batch, true, build)
    }

    fn observe_batch_with_optional_monte_carlo<F>(
        &mut self,
        batch: ContractCandidateBatch,
        estimate_required: bool,
        build: F,
    ) -> anyhow::Result<Vec<ContractBookUpdate>>
    where
        F: FnOnce(&ContractCandidate) -> anyhow::Result<Option<MonteCarloEstimateV1>>,
    {
        let mut eligible = batch
            .candidates
            .into_iter()
            .filter(|candidate| candidate.assessment.registration_eligible)
            .collect::<Vec<_>>();
        if eligible.is_empty() {
            return Ok(Vec::new());
        }
        eligible.sort_by(candidate_order);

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
        let monte_carlo = build(&primary)?;
        if estimate_required && monte_carlo.is_none() {
            return Ok(Vec::new());
        }
        if matches!(
            monte_carlo.as_ref().map(|estimate| estimate.readiness),
            Some(MonteCarloReadiness::NotReady)
        ) {
            return Ok(Vec::new());
        }
        let primary_direction = primary.draft.direction;
        let (resonance, initial_conflicts): (Vec<_>, Vec<_>) = eligible
            .into_iter()
            .partition(|candidate| candidate.draft.direction == primary_direction);
        let contract_id = ContractId::new(primary.draft.signal_ts_ms, batch.target_ts_ms);
        let forecast_id = ContractForecastId::new(primary.draft.signal_ts_ms, batch.target_ts_ms);
        let mut advice = estimate_structural_advice_v2(&primary.draft, &primary.features)?;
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
            monte_carlo,
        };
        let update = ContractBookUpdate::Registered(Box::new(registered.clone()));
        self.states.insert(
            batch.window_start_ms,
            ContractState {
                conflict_reported: !registered.initial_conflicts.is_empty(),
                registered,
                seen_paths,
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

fn path_key(candidate: &ContractCandidate) -> (String, ForecastDirection, u8, u8) {
    (
        candidate.draft.zone_id.as_str().to_owned(),
        candidate.draft.direction,
        candidate.assessment.scores.long,
        candidate.assessment.scores.short,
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
    use crate::{
        crowd_entry::{
            features::ZoneFeaturesV1,
            forecast::{
                ForecastDirection, ForecastDraft, ForecastId, IntentScores, ZoneBand, ZoneId,
                ZoneSource,
            },
            intensity::{INTENSITY_V2_VERSION, IntentAssessment, IntentDisposition},
            monte_carlo::{
                MonteCarloEstimateV1, MonteCarloParameterSnapshotV1, MonteCarloReadiness,
            },
        },
        liquidity::domain::types::DepthPressure,
    };

    use super::{ContractBook, ContractBookUpdate, ContractCandidate, ContractCandidateBatch};

    const WINDOW_START_MS: i64 = 1_200_000;
    const TARGET_TS_MS: i64 = 1_800_000;

    fn candidate(
        center: f64,
        price: f64,
        direction: ForecastDirection,
        signal_ts_ms: i64,
        window_start_ms: i64,
    ) -> ContractCandidate {
        let zone = ZoneBand::normalized(center, 5.0).unwrap();
        let zone_id = ZoneId::new(window_start_ms, zone, ZoneSource::Round).unwrap();
        let scores = match direction {
            ForecastDirection::Long => IntentScores { long: 80, short: 0 },
            ForecastDirection::Short => IntentScores { long: 0, short: 80 },
        };
        let disposition = match direction {
            ForecastDirection::Long => IntentDisposition::Long,
            ForecastDirection::Short => IntentDisposition::Short,
        };
        let draft = ForecastDraft {
            forecast_id: ForecastId::new(&zone_id, direction),
            zone_id,
            zone,
            sources: vec![ZoneSource::Round],
            direction,
            scores,
            signal_ts_ms,
            window_start_ms,
            target_ts_ms: window_start_ms + 600_000,
            entry_price: price,
        };
        let features = ZoneFeaturesV1 {
            observed_at_ms: signal_ts_ms,
            snapshot_age_ms: 100,
            max_snapshot_age_ms: 2_000,
            remaining_window_ms: 300_000,
            current_price: price,
            zone_distance_bps: ((price / zone.center) - 1.0) * 10_000.0,
            inside_zone: true,
            trade_flow_available: true,
            aggressive_buy_acceleration: Some(2.0),
            aggressive_sell_acceleration: Some(0.5),
            cvd_delta_60s: Some(match direction {
                ForecastDirection::Long => 20.0,
                ForecastDirection::Short => -20.0,
            }),
            price_change_60s_bps: Some(match direction {
                ForecastDirection::Long => 4.0,
                ForecastDirection::Short => -4.0,
            }),
            oi_change_pct: None,
            oi_age_ms: None,
            oi_is_stale: true,
            bid_change_pct_30s: Some(2.0),
            ask_change_pct_30s: Some(-8.0),
            depth_pressure: match direction {
                ForecastDirection::Long => DepthPressure::BuyStrengthening,
                ForecastDirection::Short => DepthPressure::SellStrengthening,
            },
        };
        ContractCandidate {
            draft,
            assessment: IntentAssessment {
                intensity_version: INTENSITY_V2_VERSION.to_owned(),
                disposition,
                scores,
                long_contributions: Vec::new(),
                short_contributions: Vec::new(),
                blockers: Vec::new(),
                registration_eligible: true,
            },
            features,
        }
    }

    fn batch(candidates: Vec<ContractCandidate>) -> ContractCandidateBatch {
        ContractCandidateBatch::new(candidates).unwrap()
    }

    fn monte_carlo(seed: u64) -> MonteCarloEstimateV1 {
        MonteCarloEstimateV1::ready(
            seed,
            1_000,
            99_900.0,
            100_000.0,
            0.65,
            0.25,
            0.10,
            0.58,
            0.42,
            0.54,
            0.62,
            MonteCarloParameterSnapshotV1::default(),
        )
        .unwrap()
    }

    #[test]
    fn first_snapshot_registers_one_contract_and_keeps_all_resonance_zones() {
        let price = 100_000.0;
        let near = candidate(
            100_000.0,
            price,
            ForecastDirection::Long,
            WINDOW_START_MS,
            WINDOW_START_MS,
        );
        let far = candidate(
            100_200.0,
            price,
            ForecastDirection::Long,
            WINDOW_START_MS,
            WINDOW_START_MS,
        );
        let middle = candidate(
            99_800.0,
            price,
            ForecastDirection::Long,
            WINDOW_START_MS,
            WINDOW_START_MS,
        );
        let near_zone_id = near.draft.zone_id.as_str().to_owned();
        let far_zone_id = far.draft.zone_id.as_str().to_owned();
        let mut book = ContractBook::default();

        let updates = book.observe_batch(batch(vec![far, near, middle])).unwrap();

        let ContractBookUpdate::Registered(registered) = &updates[0] else {
            panic!("first update must register the contract");
        };
        assert_eq!(updates.len(), 1);
        assert_eq!(book.registration_count(), 1);
        assert_eq!(registered.primary.draft.zone_id.as_str(), near_zone_id);
        assert_eq!(registered.resonance.len(), 2);
        assert_eq!(registered.window_start_ms, WINDOW_START_MS);
        assert_eq!(registered.target_ts_ms, TARGET_TS_MS);
        assert!(!registered.contract_id.as_str().contains(&near_zone_id));
        assert!(!registered.forecast_id.as_str().contains(&far_zone_id));
    }

    #[test]
    fn first_registration_identity_is_anchored_to_its_exact_signal_horizon() {
        let signal_ts_ms = 1_623_456;
        let mut book = ContractBook::default();
        let primary = candidate(
            100_000.0,
            100_000.0,
            ForecastDirection::Long,
            signal_ts_ms,
            signal_ts_ms,
        );

        let updates = book.observe_batch(batch(vec![primary])).unwrap();
        let ContractBookUpdate::Registered(registered) = &updates[0] else {
            panic!("expected signal-relative contract registration");
        };

        assert_eq!(registered.signal_ts_ms, signal_ts_ms);
        assert_eq!(registered.window_start_ms, registered.signal_ts_ms);
        assert_eq!(registered.target_ts_ms - registered.signal_ts_ms, 600_000);
        assert_eq!(
            registered.contract_id.as_str(),
            "crowd-entry-signal-10m:v1:1623456:2223456"
        );
        assert_eq!(
            registered.forecast_id.as_str(),
            "crowd-entry-contract-v3:1623456:2223456"
        );
    }

    #[test]
    fn first_registration_rejects_a_non_signal_relative_target() {
        let signal_ts_ms = 1_623_456;
        let mut invalid = candidate(
            100_000.0,
            100_000.0,
            ForecastDirection::Long,
            signal_ts_ms,
            signal_ts_ms,
        );
        invalid.draft.target_ts_ms += 1;
        let mut book = ContractBook::default();

        let error = book
            .observe_batch(batch(vec![invalid]))
            .expect_err("invalid first-registration horizon must fail closed");

        assert!(error.to_string().contains("600 seconds"));
        assert_eq!(book.registration_count(), 0);
    }

    #[test]
    fn later_same_side_zone_is_path_only_and_deduplicated() {
        let price = 100_000.0;
        let initial = candidate(
            100_000.0,
            price,
            ForecastDirection::Long,
            WINDOW_START_MS,
            WINDOW_START_MS,
        );
        let later = candidate(
            100_200.0,
            price,
            ForecastDirection::Long,
            1_510_000,
            WINDOW_START_MS,
        );
        let mut book = ContractBook::default();
        book.observe_batch(batch(vec![initial])).unwrap();

        let first_path = book.observe_batch(batch(vec![later.clone()])).unwrap();
        let repeated = book.observe_batch(batch(vec![later])).unwrap();

        assert!(matches!(
            first_path.as_slice(),
            [ContractBookUpdate::PathResonance { .. }]
        ));
        assert!(repeated.is_empty());
        assert_eq!(book.registration_count(), 1);
    }

    #[test]
    fn changed_scores_in_the_same_zone_update_path_without_retriggering_advice() {
        let price = 100_000.0;
        let initial = candidate(
            100_000.0,
            price,
            ForecastDirection::Long,
            WINDOW_START_MS,
            WINDOW_START_MS,
        );
        let mut changed = initial.clone();
        changed.draft.signal_ts_ms = 1_510_000;
        changed.features.observed_at_ms = 1_510_000;
        changed.draft.scores = IntentScores {
            long: 100,
            short: 0,
        };
        changed.assessment.scores = changed.draft.scores;
        let mut book = ContractBook::default();
        let registration = book.observe_batch(batch(vec![initial])).unwrap();
        let ContractBookUpdate::Registered(frozen) = &registration[0] else {
            panic!("expected registration");
        };
        let frozen_advice = frozen.advice.clone();

        let path = book.observe_batch(batch(vec![changed])).unwrap();

        assert!(matches!(
            path.as_slice(),
            [ContractBookUpdate::PathResonance { .. }]
        ));
        assert_eq!(book.registration_count(), 1);
        assert_eq!(book.get(WINDOW_START_MS).unwrap().advice, frozen_advice);
    }

    #[test]
    fn later_opposite_side_emits_one_conflict_without_recomputing_frozen_advice() {
        let price = 100_000.0;
        let initial = candidate(
            100_000.0,
            price,
            ForecastDirection::Long,
            WINDOW_START_MS,
            WINDOW_START_MS,
        );
        let opposite = candidate(
            100_200.0,
            price,
            ForecastDirection::Short,
            1_510_000,
            WINDOW_START_MS,
        );
        let mut book = ContractBook::default();
        let registration = book.observe_batch(batch(vec![initial])).unwrap();
        let ContractBookUpdate::Registered(frozen) = &registration[0] else {
            panic!("expected registration");
        };
        let frozen_advice = frozen.advice.clone();

        let conflict = book.observe_batch(batch(vec![opposite.clone()])).unwrap();
        let repeated = book.observe_batch(batch(vec![opposite])).unwrap();

        assert!(matches!(
            conflict.as_slice(),
            [ContractBookUpdate::PathConflict { .. }]
        ));
        assert!(repeated.is_empty());
        assert_eq!(book.get(WINDOW_START_MS).unwrap().advice, frozen_advice);
        assert_eq!(
            book.get(WINDOW_START_MS).unwrap().target_ts_ms,
            TARGET_TS_MS
        );
    }

    #[test]
    fn simultaneous_opposite_signal_is_retained_without_creating_a_second_forecast() {
        let price = 100_000.0;
        let primary = candidate(
            100_000.0,
            price,
            ForecastDirection::Long,
            WINDOW_START_MS,
            WINDOW_START_MS,
        );
        let opposite = candidate(
            100_200.0,
            price,
            ForecastDirection::Short,
            WINDOW_START_MS,
            WINDOW_START_MS,
        );
        let mut book = ContractBook::default();

        let updates = book.observe_batch(batch(vec![opposite, primary])).unwrap();
        let ContractBookUpdate::Registered(registered) = &updates[0] else {
            panic!("expected registration");
        };

        assert_eq!(registered.initial_conflicts.len(), 1);
        assert!(registered.resonance.is_empty());
        assert_eq!(book.registration_count(), 1);
    }

    #[test]
    fn next_wall_clock_window_registers_independently() {
        let price = 100_000.0;
        let mut book = ContractBook::default();
        let first = candidate(
            100_000.0,
            price,
            ForecastDirection::Long,
            WINDOW_START_MS,
            WINDOW_START_MS,
        );
        let second = candidate(
            100_000.0,
            price,
            ForecastDirection::Short,
            TARGET_TS_MS,
            TARGET_TS_MS,
        );

        book.observe_batch(batch(vec![first])).unwrap();
        let updates = book.observe_batch(batch(vec![second])).unwrap();

        assert!(matches!(
            updates.as_slice(),
            [ContractBookUpdate::Registered(_)]
        ));
        assert_eq!(book.registration_count(), 2);
    }

    #[test]
    fn monte_carlo_is_built_once_after_primary_selection_and_frozen() {
        let price = 100_000.0;
        let near = candidate(
            100_000.0,
            price,
            ForecastDirection::Long,
            WINDOW_START_MS,
            WINDOW_START_MS,
        );
        let far = candidate(
            100_200.0,
            price,
            ForecastDirection::Long,
            WINDOW_START_MS,
            WINDOW_START_MS,
        );
        let later = candidate(
            99_800.0,
            price,
            ForecastDirection::Short,
            1_510_000,
            WINDOW_START_MS,
        );
        let near_id = near.draft.zone_id.as_str().to_owned();
        let mut build_count = 0;
        let mut book = ContractBook::default();

        let updates = book
            .observe_batch_with_monte_carlo(batch(vec![far, near]), |primary| {
                build_count += 1;
                assert_eq!(primary.draft.zone_id.as_str(), near_id);
                Ok(monte_carlo(77))
            })
            .unwrap();
        let ContractBookUpdate::Registered(registered) = &updates[0] else {
            panic!("expected registration");
        };
        assert_eq!(registered.monte_carlo.as_ref().unwrap().seed, 77);

        book.observe_batch_with_monte_carlo(batch(vec![later]), |_| {
            build_count += 1;
            Ok(monte_carlo(99))
        })
        .unwrap();

        assert_eq!(build_count, 1);
        assert_eq!(
            book.get(WINDOW_START_MS)
                .unwrap()
                .monte_carlo
                .as_ref()
                .unwrap()
                .seed,
            77
        );
    }

    #[test]
    fn not_ready_monte_carlo_waits_then_freezes_first_ready_estimate() {
        const READY_SIGNAL_MS: i64 = 1_510_000;
        let initial = candidate(
            100_000.0,
            100_000.0,
            ForecastDirection::Long,
            WINDOW_START_MS,
            WINDOW_START_MS,
        );
        let later = candidate(
            100_200.0,
            100_000.0,
            ForecastDirection::Long,
            READY_SIGNAL_MS,
            READY_SIGNAL_MS,
        );
        let mut build_count = 0;
        let mut book = ContractBook::default();
        let initial_updates = book
            .observe_batch_with_monte_carlo(batch(vec![initial]), |_| {
                build_count += 1;
                MonteCarloEstimateV1::not_ready(
                    88,
                    20_000,
                    99_900.0,
                    100_000.0,
                    vec!["insufficient_recent_trades".to_owned()],
                    MonteCarloParameterSnapshotV1::default(),
                )
            })
            .unwrap();

        assert!(initial_updates.is_empty());
        assert!(book.get(WINDOW_START_MS).is_none());
        assert_eq!(book.registration_count(), 0);

        let ready_updates = book
            .observe_batch_with_monte_carlo(batch(vec![later]), |_| {
                build_count += 1;
                Ok(monte_carlo(99))
            })
            .unwrap();

        assert!(matches!(
            ready_updates.as_slice(),
            [ContractBookUpdate::Registered(_)]
        ));

        let frozen_path = candidate(
            100_300.0,
            100_000.0,
            ForecastDirection::Short,
            1_520_000,
            READY_SIGNAL_MS,
        );
        book.observe_batch_with_monte_carlo(batch(vec![frozen_path]), |_| {
            build_count += 1;
            Ok(monte_carlo(100))
        })
        .unwrap();

        let frozen = book
            .get(READY_SIGNAL_MS)
            .unwrap()
            .monte_carlo
            .as_ref()
            .unwrap();
        assert_eq!(build_count, 2);
        assert_eq!(book.registration_count(), 1);
        assert_eq!(frozen.readiness, MonteCarloReadiness::Ready);
        assert_eq!(frozen.seed, 99);
    }

    #[test]
    fn external_probability_gate_can_wait_without_registering() {
        let batch = ContractCandidateBatch::new(vec![candidate(
            100_000.0,
            100_000.0,
            ForecastDirection::Long,
            WINDOW_START_MS,
            WINDOW_START_MS,
        )])
        .unwrap();
        let mut book = ContractBook::default();

        let waiting = book
            .observe_batch_with_registration_gate(batch.clone(), |_| Ok(None))
            .unwrap();
        let released = book
            .observe_batch_with_registration_gate(batch, |_| Ok(Some(monte_carlo(7))))
            .unwrap();

        assert!(waiting.is_empty());
        assert_eq!(released.len(), 1);
        assert_eq!(book.registration_count(), 1);
    }
}
