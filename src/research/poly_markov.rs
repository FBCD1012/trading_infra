use std::collections::{BTreeMap, BTreeSet};

use anyhow::ensure;

use crate::{
    alpha::poly_markov::{
        DistanceState, FrozenPolyMarkovModelV1, FrozenTransitionTable, MarkovLeg,
        POLY_MARKOV_SCHEMA_VERSION, distance_state, probability_bucket, probability_prior_mass,
    },
    features::poly_two_leg_time::SamplePhase,
};

#[derive(Debug, Clone, PartialEq)]
pub struct PolyMarkovTrainingEvent {
    pub event_id: String,
    pub phase: SamplePhase,
    pub sample_time_ms: i64,
    pub target_markout_ms: i64,
    pub timely: bool,
    pub complete: bool,
    pub from_z_to_strike: f64,
    pub to_z_to_strike: f64,
    pub remaining_volatility_bps: f64,
    pub leg_up_probability: f64,
}

#[derive(Debug, Default)]
struct TransitionCounts {
    state_counts: [f64; 5],
    events: BTreeSet<String>,
}

pub fn train_poly_markov_model(
    events: &[PolyMarkovTrainingEvent],
    protocol_hash: &str,
    z_boundaries: [f64; 4],
    probability_boundaries: Vec<f64>,
    volatility_boundaries_bps: Vec<f64>,
    dirichlet_strength: f64,
) -> anyhow::Result<FrozenPolyMarkovModelV1> {
    ensure!(
        !protocol_hash.is_empty(),
        "Poly Markov protocol hash is empty"
    );
    ensure!(
        z_boundaries.iter().all(|value| value.is_finite())
            && z_boundaries.windows(2).all(|pair| pair[0] < pair[1]),
        "invalid z boundaries"
    );
    ensure!(
        probability_boundaries
            .iter()
            .all(|value| value.is_finite() && (0.0..=1.0).contains(value))
            && probability_boundaries
                .windows(2)
                .all(|pair| pair[0] < pair[1]),
        "invalid probability boundaries"
    );
    ensure!(
        volatility_boundaries_bps
            .iter()
            .all(|value| value.is_finite() && *value >= 0.0)
            && volatility_boundaries_bps
                .windows(2)
                .all(|pair| pair[0] < pair[1]),
        "invalid volatility boundaries"
    );
    ensure!(
        dirichlet_strength.is_finite() && dirichlet_strength > 0.0,
        "invalid Dirichlet strength"
    );

    let mut seen = BTreeSet::new();
    let mut grouped =
        BTreeMap::<(MarkovLeg, SamplePhase, usize, DistanceState, usize), TransitionCounts>::new();
    let mut trained_through_ms = i64::MIN;
    let mut second_leg_probability_sum = 0.0;
    let mut second_leg_probability_count = 0_usize;

    for event in events {
        if !event.timely
            || !event.complete
            || event.event_id.is_empty()
            || !event.from_z_to_strike.is_finite()
            || !event.to_z_to_strike.is_finite()
            || !event.remaining_volatility_bps.is_finite()
            || event.remaining_volatility_bps < 0.0
            || !event.leg_up_probability.is_finite()
            || !(0.0..=1.0).contains(&event.leg_up_probability)
            || !seen.insert((event.event_id.clone(), event.phase))
        {
            continue;
        }
        let leg = match event.phase {
            SamplePhase::M0 | SamplePhase::M3 => MarkovLeg::First,
            SamplePhase::M5 | SamplePhase::M8 => MarkovLeg::Second,
        };
        let from_state = distance_state(event.from_z_to_strike, z_boundaries);
        let to_state = distance_state(event.to_z_to_strike, z_boundaries);
        let probability_bucket =
            probability_bucket(event.leg_up_probability, &probability_boundaries);
        let volatility_bucket = crate::alpha::poly_markov::numeric_bucket(
            event.remaining_volatility_bps,
            &volatility_boundaries_bps,
        );
        let counts = grouped
            .entry((
                leg,
                event.phase,
                volatility_bucket,
                from_state,
                probability_bucket,
            ))
            .or_default();
        counts.state_counts[to_state.index()] += 1.0;
        counts.events.insert(event.event_id.clone());
        trained_through_ms = trained_through_ms.max(event.target_markout_ms);
        if leg == MarkovLeg::Second {
            second_leg_probability_sum += event.leg_up_probability;
            second_leg_probability_count += 1;
        }
    }

    ensure!(
        !grouped.is_empty(),
        "no eligible Poly Markov training events"
    );
    let second_leg_prior_up_probability = if second_leg_probability_count == 0 {
        0.5
    } else {
        second_leg_probability_sum / second_leg_probability_count as f64
    };
    let mut transition_tables = Vec::with_capacity(grouped.len());
    for ((leg, sample_phase, volatility_bucket, from_state, probability_bucket), counts) in grouped
    {
        let total = counts.state_counts.iter().sum::<f64>();
        let prior_probability =
            crate::alpha::poly_markov::bucket_midpoint(probability_bucket, &probability_boundaries);
        let prior = probability_prior_mass(prior_probability);
        let denominator = total + dirichlet_strength;
        let mut terminal_state_mass = [0.0; 5];
        for index in 0..terminal_state_mass.len() {
            terminal_state_mass[index] =
                (counts.state_counts[index] + dirichlet_strength * prior[index]) / denominator;
        }
        transition_tables.push(FrozenTransitionTable {
            leg,
            sample_phase,
            volatility_bucket,
            from_state,
            probability_bucket,
            terminal_state_mass,
            independent_events: counts.events.len(),
            effective_samples: total,
        });
    }

    let mut model = FrozenPolyMarkovModelV1 {
        schema_version: POLY_MARKOV_SCHEMA_VERSION.to_string(),
        model_version: String::new(),
        protocol_hash: protocol_hash.to_string(),
        trained_through_ms,
        z_boundaries,
        probability_boundaries,
        volatility_boundaries_bps,
        dirichlet_strength,
        second_leg_prior_up_probability,
        transition_tables,
        shadow_actionable: false,
    };
    let training_ids = events
        .iter()
        .filter(|event| event.timely && event.complete)
        .map(|event| format!("{}:{:?}", event.event_id, event.phase))
        .collect::<BTreeSet<_>>();
    let content = serde_json::to_vec(&(&model, training_ids))?;
    model.model_version = format!("poly-markov-v2-{}", stable_hash_bytes(&content));
    model.validate()?;
    Ok(model)
}

fn stable_hash_bytes(value: &[u8]) -> String {
    let mut hash = 0xcbf29ce484222325_u64;
    for byte in value {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x100000001b3);
    }
    format!("{hash:016x}")
}
