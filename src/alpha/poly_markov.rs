use anyhow::{Context, ensure};
use serde::{Deserialize, Serialize};

use crate::features::poly_two_leg_time::SamplePhase;

pub const POLY_MARKOV_SCHEMA_VERSION: &str = "poly-markov-model.v2";
const MASS_TOLERANCE: f64 = 1e-9;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DistanceState {
    FarBelow,
    Below,
    NearStrike,
    Above,
    FarAbove,
}

impl DistanceState {
    pub const ALL: [Self; 5] = [
        Self::FarBelow,
        Self::Below,
        Self::NearStrike,
        Self::Above,
        Self::FarAbove,
    ];

    pub const fn index(self) -> usize {
        match self {
            Self::FarBelow => 0,
            Self::Below => 1,
            Self::NearStrike => 2,
            Self::Above => 3,
            Self::FarAbove => 4,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MarkovLeg {
    First,
    Second,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FrozenTransitionTable {
    pub leg: MarkovLeg,
    pub sample_phase: SamplePhase,
    pub volatility_bucket: usize,
    pub from_state: DistanceState,
    pub probability_bucket: usize,
    pub terminal_state_mass: [f64; 5],
    pub independent_events: usize,
    pub effective_samples: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FrozenPolyMarkovModelV1 {
    pub schema_version: String,
    pub model_version: String,
    pub protocol_hash: String,
    pub trained_through_ms: i64,
    pub z_boundaries: [f64; 4],
    pub probability_boundaries: Vec<f64>,
    pub volatility_boundaries_bps: Vec<f64>,
    pub dirichlet_strength: f64,
    pub second_leg_prior_up_probability: f64,
    pub transition_tables: Vec<FrozenTransitionTable>,
    pub shadow_actionable: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct PolyMarkovObservation {
    pub observation_id: String,
    pub sample_time_ms: i64,
    pub phase: SamplePhase,
    pub z_to_strike: f64,
    pub remaining_volatility_bps: f64,
    pub leg_up_probability: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PolyPathProjectionV1 {
    pub up_probability: Option<f64>,
    pub ready: bool,
    pub independent_events: usize,
    pub effective_samples: f64,
    pub backoff_level: String,
    pub terminal_state_mass: [f64; 5],
    pub blockers: Vec<String>,
}

impl FrozenPolyMarkovModelV1 {
    pub fn validate(&self) -> anyhow::Result<()> {
        ensure!(
            self.schema_version == POLY_MARKOV_SCHEMA_VERSION,
            "unsupported Poly Markov schema `{}`",
            self.schema_version
        );
        ensure!(
            !self.protocol_hash.is_empty(),
            "Poly Markov protocol hash is empty"
        );
        ensure!(
            self.z_boundaries.iter().all(|value| value.is_finite())
                && self.z_boundaries.windows(2).all(|pair| pair[0] < pair[1]),
            "invalid Poly Markov z boundaries"
        );
        ensure!(
            valid_boundaries(&self.probability_boundaries),
            "invalid Poly Markov probability boundaries"
        );
        ensure!(
            valid_positive_boundaries(&self.volatility_boundaries_bps),
            "invalid Poly Markov volatility boundaries"
        );
        ensure!(
            self.dirichlet_strength.is_finite() && self.dirichlet_strength > 0.0,
            "invalid Poly Markov Dirichlet strength"
        );
        ensure!(
            valid_probability(self.second_leg_prior_up_probability),
            "invalid second-leg prior probability"
        );
        for table in &self.transition_tables {
            ensure!(
                matches!(
                    (table.leg, table.sample_phase),
                    (MarkovLeg::First, SamplePhase::M0 | SamplePhase::M3)
                        | (MarkovLeg::Second, SamplePhase::M5 | SamplePhase::M8)
                ),
                "transition leg/sample phase mismatch"
            );
            ensure!(
                table.probability_bucket <= self.probability_boundaries.len(),
                "transition probability bucket is out of range"
            );
            ensure!(
                table.volatility_bucket <= self.volatility_boundaries_bps.len(),
                "transition volatility bucket is out of range"
            );
            ensure!(
                table.effective_samples.is_finite() && table.effective_samples >= 0.0,
                "invalid effective sample count"
            );
            ensure!(
                valid_mass(&table.terminal_state_mass),
                "transition row does not contain normalized probability mass"
            );
        }
        Ok(())
    }

    pub fn distance_state(&self, z_to_strike: f64) -> DistanceState {
        distance_state(z_to_strike, self.z_boundaries)
    }

    pub fn probability_bucket(&self, probability: f64) -> usize {
        probability_bucket(probability, &self.probability_boundaries)
    }

    pub fn volatility_bucket(&self, remaining_volatility_bps: f64) -> usize {
        numeric_bucket(remaining_volatility_bps, &self.volatility_boundaries_bps)
    }
}

pub fn project_poly_path(
    model: &FrozenPolyMarkovModelV1,
    observation: &PolyMarkovObservation,
    protocol_hash: &str,
) -> PolyPathProjectionV1 {
    let mut blockers = Vec::new();
    if let Err(error) = model.validate() {
        blockers.push(format!("invalid_model:{error}"));
    }
    if model.protocol_hash != protocol_hash {
        blockers.push("protocol_mismatch".to_string());
    }
    if model.trained_through_ms >= observation.sample_time_ms {
        blockers.push("model_not_prior".to_string());
    }
    if !observation.z_to_strike.is_finite() {
        blockers.push("invalid_z_to_strike".to_string());
    }
    if !valid_probability(observation.leg_up_probability) {
        blockers.push("invalid_leg_probability".to_string());
    }
    if !observation.remaining_volatility_bps.is_finite()
        || observation.remaining_volatility_bps < 0.0
    {
        blockers.push("invalid_remaining_volatility".to_string());
    }
    if !blockers.is_empty() {
        return blocked_projection(blockers);
    }

    let from_state = model.distance_state(observation.z_to_strike);
    let probability_bucket = model.probability_bucket(observation.leg_up_probability);
    let volatility_bucket = model.volatility_bucket(observation.remaining_volatility_bps);
    let projection = match observation.phase {
        SamplePhase::M0 | SamplePhase::M3 => project_first_leg(
            model,
            observation.phase,
            volatility_bucket,
            from_state,
            probability_bucket,
        ),
        SamplePhase::M5 | SamplePhase::M8 => lookup_transition(
            model,
            MarkovLeg::Second,
            observation.phase,
            volatility_bucket,
            from_state,
            probability_bucket,
        )
        .map(|lookup| ProjectionWork {
            mass: lookup.mass,
            independent_events: lookup.independent_events,
            effective_samples: lookup.effective_samples,
            backoff_level: lookup.backoff_level,
        }),
    };

    let Some(projection) = projection else {
        return blocked_projection(vec!["transition_unavailable".to_string()]);
    };
    if projection.independent_events == 0 || projection.effective_samples <= 0.0 {
        return blocked_projection(vec!["transition_has_no_empirical_evidence".to_string()]);
    }
    let up_probability = terminal_up_probability(&projection.mass);
    PolyPathProjectionV1 {
        up_probability: Some(up_probability),
        ready: true,
        independent_events: projection.independent_events,
        effective_samples: projection.effective_samples,
        backoff_level: projection.backoff_level.to_string(),
        terminal_state_mass: projection.mass,
        blockers: Vec::new(),
    }
}

fn project_first_leg(
    model: &FrozenPolyMarkovModelV1,
    phase: SamplePhase,
    volatility_bucket: usize,
    from_state: DistanceState,
    first_probability_bucket: usize,
) -> Option<ProjectionWork> {
    let first = lookup_transition(
        model,
        MarkovLeg::First,
        phase,
        volatility_bucket,
        from_state,
        first_probability_bucket,
    )?;
    let second_bucket = model.probability_bucket(model.second_leg_prior_up_probability);
    let mut terminal_mass = [0.0; 5];
    let mut independent_events = first.independent_events;
    let mut effective_samples = first.effective_samples;
    let mut backoff_level = first.backoff_level;

    for state in DistanceState::ALL {
        let state_mass = first.mass[state.index()];
        if state_mass <= 0.0 {
            continue;
        }
        let second = lookup_transition(
            model,
            MarkovLeg::Second,
            SamplePhase::M5,
            volatility_bucket,
            state,
            second_bucket,
        )?;
        for (target, value) in terminal_mass.iter_mut().zip(second.mass) {
            *target += state_mass * value;
        }
        independent_events = independent_events.min(second.independent_events);
        effective_samples = effective_samples.min(second.effective_samples);
        backoff_level = backoff_level.worst(second.backoff_level);
    }

    normalize_mass(&mut terminal_mass)?;
    Some(ProjectionWork {
        mass: terminal_mass,
        independent_events,
        effective_samples,
        backoff_level,
    })
}

#[derive(Debug, Clone)]
struct ProjectionWork {
    mass: [f64; 5],
    independent_events: usize,
    effective_samples: f64,
    backoff_level: BackoffLevel,
}

#[derive(Debug, Clone)]
struct TransitionLookup {
    mass: [f64; 5],
    independent_events: usize,
    effective_samples: f64,
    backoff_level: BackoffLevel,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum BackoffLevel {
    Exact,
    VolatilityBucket,
    ProbabilityBucket,
    FromState,
    Phase,
    DirichletPrior,
}

impl BackoffLevel {
    const fn as_str(self) -> &'static str {
        match self {
            Self::Exact => "exact",
            Self::VolatilityBucket => "volatility_bucket",
            Self::ProbabilityBucket => "probability_bucket",
            Self::FromState => "from_state",
            Self::Phase => "phase",
            Self::DirichletPrior => "dirichlet_prior",
        }
    }

    fn worst(self, other: Self) -> Self {
        self.max(other)
    }
}

impl std::fmt::Display for BackoffLevel {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(self.as_str())
    }
}

fn lookup_transition(
    model: &FrozenPolyMarkovModelV1,
    leg: MarkovLeg,
    phase: SamplePhase,
    volatility_bucket: usize,
    from_state: DistanceState,
    probability_bucket: usize,
) -> Option<TransitionLookup> {
    if let Some(table) = model.transition_tables.iter().find(|table| {
        table.leg == leg
            && table.sample_phase == phase
            && table.volatility_bucket == volatility_bucket
            && table.from_state == from_state
            && table.probability_bucket == probability_bucket
    }) {
        return Some(lookup_from_tables(
            [table],
            model,
            probability_bucket,
            BackoffLevel::Exact,
            false,
        ));
    }

    let same_phase_state_probability = model
        .transition_tables
        .iter()
        .filter(|table| {
            table.leg == leg
                && table.sample_phase == phase
                && table.from_state == from_state
                && table.probability_bucket == probability_bucket
        })
        .collect::<Vec<_>>();
    if !same_phase_state_probability.is_empty() {
        return Some(lookup_from_tables(
            same_phase_state_probability,
            model,
            probability_bucket,
            BackoffLevel::VolatilityBucket,
            true,
        ));
    }

    let same_probability = model
        .transition_tables
        .iter()
        .filter(|table| {
            table.leg == leg
                && table.sample_phase == phase
                && table.probability_bucket == probability_bucket
        })
        .collect::<Vec<_>>();
    if !same_probability.is_empty() {
        return Some(lookup_from_tables(
            same_probability,
            model,
            probability_bucket,
            BackoffLevel::ProbabilityBucket,
            true,
        ));
    }

    let same_state = model
        .transition_tables
        .iter()
        .filter(|table| {
            table.leg == leg && table.sample_phase == phase && table.from_state == from_state
        })
        .collect::<Vec<_>>();
    if !same_state.is_empty() {
        return Some(lookup_from_tables(
            same_state,
            model,
            probability_bucket,
            BackoffLevel::FromState,
            true,
        ));
    }

    let same_phase = model
        .transition_tables
        .iter()
        .filter(|table| table.leg == leg && table.sample_phase == phase)
        .collect::<Vec<_>>();
    if !same_phase.is_empty() {
        return Some(lookup_from_tables(
            same_phase,
            model,
            probability_bucket,
            BackoffLevel::Phase,
            true,
        ));
    }

    let probability = bucket_midpoint(probability_bucket, &model.probability_boundaries);
    Some(TransitionLookup {
        mass: probability_prior_mass(probability),
        independent_events: 0,
        effective_samples: 0.0,
        backoff_level: BackoffLevel::DirichletPrior,
    })
}

fn lookup_from_tables<'a>(
    tables: impl IntoIterator<Item = &'a FrozenTransitionTable>,
    model: &FrozenPolyMarkovModelV1,
    probability_bucket: usize,
    backoff_level: BackoffLevel,
    smooth: bool,
) -> TransitionLookup {
    let tables = tables.into_iter().collect::<Vec<_>>();
    let total_weight = tables
        .iter()
        .map(|table| table.effective_samples.max(1.0))
        .sum::<f64>();
    let mut mass = [0.0; 5];
    for table in &tables {
        let weight = table.effective_samples.max(1.0);
        for (target, value) in mass.iter_mut().zip(table.terminal_state_mass) {
            *target += weight * value;
        }
    }
    if total_weight > 0.0 {
        for value in &mut mass {
            *value /= total_weight;
        }
    }
    if smooth {
        let prior = probability_prior_mass(bucket_midpoint(
            probability_bucket,
            &model.probability_boundaries,
        ));
        let denominator = total_weight + model.dirichlet_strength;
        for index in 0..mass.len() {
            mass[index] = (total_weight * mass[index] + model.dirichlet_strength * prior[index])
                / denominator;
        }
    }
    let _ = normalize_mass(&mut mass);
    TransitionLookup {
        mass,
        independent_events: tables.iter().map(|table| table.independent_events).sum(),
        effective_samples: tables.iter().map(|table| table.effective_samples).sum(),
        backoff_level,
    }
}

fn terminal_up_probability(mass: &[f64; 5]) -> f64 {
    (mass[DistanceState::Above.index()]
        + mass[DistanceState::FarAbove.index()]
        + 0.5 * mass[DistanceState::NearStrike.index()])
    .clamp(0.0, 1.0)
}

pub(crate) fn distance_state(z_to_strike: f64, boundaries: [f64; 4]) -> DistanceState {
    if z_to_strike < boundaries[0] {
        DistanceState::FarBelow
    } else if z_to_strike < boundaries[1] {
        DistanceState::Below
    } else if z_to_strike < boundaries[2] {
        DistanceState::NearStrike
    } else if z_to_strike < boundaries[3] {
        DistanceState::Above
    } else {
        DistanceState::FarAbove
    }
}

pub(crate) fn probability_bucket(probability: f64, boundaries: &[f64]) -> usize {
    boundaries
        .iter()
        .take_while(|boundary| probability >= **boundary)
        .count()
}

pub(crate) fn bucket_midpoint(bucket: usize, boundaries: &[f64]) -> f64 {
    let lower = bucket
        .checked_sub(1)
        .and_then(|index| boundaries.get(index).copied())
        .unwrap_or(0.0);
    let upper = boundaries.get(bucket).copied().unwrap_or(1.0);
    (lower + upper) / 2.0
}

pub(crate) fn probability_prior_mass(probability: f64) -> [f64; 5] {
    let probability = probability.clamp(0.0, 1.0);
    [
        0.55 * (1.0 - probability),
        0.35 * (1.0 - probability),
        0.10,
        0.35 * probability,
        0.55 * probability,
    ]
}

fn valid_probability(probability: f64) -> bool {
    probability.is_finite() && (0.0..=1.0).contains(&probability)
}

fn valid_boundaries(boundaries: &[f64]) -> bool {
    boundaries.iter().all(|value| valid_probability(*value))
        && boundaries.windows(2).all(|pair| pair[0] < pair[1])
}

fn valid_positive_boundaries(boundaries: &[f64]) -> bool {
    boundaries
        .iter()
        .all(|value| value.is_finite() && *value >= 0.0)
        && boundaries.windows(2).all(|pair| pair[0] < pair[1])
}

pub(crate) fn numeric_bucket(value: f64, boundaries: &[f64]) -> usize {
    boundaries
        .iter()
        .take_while(|boundary| value >= **boundary)
        .count()
}

fn valid_mass(mass: &[f64; 5]) -> bool {
    mass.iter().all(|value| value.is_finite() && *value >= 0.0)
        && (mass.iter().sum::<f64>() - 1.0).abs() <= MASS_TOLERANCE
}

fn normalize_mass(mass: &mut [f64; 5]) -> Option<()> {
    let total = mass.iter().sum::<f64>();
    if !total.is_finite() || total <= 0.0 {
        return None;
    }
    for value in mass {
        *value = (*value / total).max(0.0);
    }
    Some(())
}

fn blocked_projection(blockers: Vec<String>) -> PolyPathProjectionV1 {
    PolyPathProjectionV1 {
        up_probability: None,
        ready: false,
        independent_events: 0,
        effective_samples: 0.0,
        backoff_level: "unavailable".to_string(),
        terminal_state_mass: [0.0; 5],
        blockers,
    }
}

pub fn load_frozen_poly_markov_model(
    path: &std::path::Path,
) -> anyhow::Result<FrozenPolyMarkovModelV1> {
    let bytes = std::fs::read(path)
        .with_context(|| format!("failed to read Poly Markov model {}", path.display()))?;
    let model: FrozenPolyMarkovModelV1 = serde_json::from_slice(&bytes)
        .with_context(|| format!("failed to decode Poly Markov model {}", path.display()))?;
    model.validate()?;
    Ok(model)
}
