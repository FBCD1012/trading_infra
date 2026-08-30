use anyhow::ensure;
use serde::{Deserialize, Serialize};

use super::{JointShadowPolicyV1, PathPhaseInputV1};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PricingDirectionV1 {
    Up,
    Down,
    Uncertain,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PricingRelationV1 {
    AlignedUp,
    AlignedDown,
    StrengtheningUp,
    StrengtheningDown,
    WeakeningUp,
    WeakeningDown,
    FlipUpToDown,
    FlipDownToUp,
    BothUncertain,
    M2Only,
    M3Only,
    Unavailable,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PathGeometryV1 {
    Symmetric,
    UpperDominant,
    LowerDominant,
    WideTwoSided,
    Contracting,
    Expanding,
    DominanceFlip,
    PhaseOnly,
    Unavailable,
    Invalid,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StrikeSurvivalV1 {
    ProtectedP95,
    ProtectedP80,
    FragileP50ToP80,
    ExposedInsideP50,
    AlreadyWrongSide,
    DirectionUncertain,
    PathUnavailable,
    Invalid,
}

pub fn pricing_direction(up_probability: f64, policy: &JointShadowPolicyV1) -> PricingDirectionV1 {
    if !up_probability.is_finite() {
        return PricingDirectionV1::Uncertain;
    }
    let lower = 0.5 - policy.uncertain_probability_width;
    let upper = 0.5 + policy.uncertain_probability_width;
    if up_probability < lower {
        PricingDirectionV1::Down
    } else if up_probability > upper {
        PricingDirectionV1::Up
    } else {
        PricingDirectionV1::Uncertain
    }
}

pub fn classify_pricing_relation(
    m2_up_probability: Option<f64>,
    m3_up_probability: Option<f64>,
    policy: &JointShadowPolicyV1,
) -> PricingRelationV1 {
    let (Some(m2), Some(m3)) = (m2_up_probability, m3_up_probability) else {
        return match (m2_up_probability, m3_up_probability) {
            (Some(_), None) => PricingRelationV1::M2Only,
            (None, Some(_)) => PricingRelationV1::M3Only,
            (None, None) => PricingRelationV1::Unavailable,
            (Some(_), Some(_)) => unreachable!(),
        };
    };
    let m2_direction = pricing_direction(m2, policy);
    let m3_direction = pricing_direction(m3, policy);
    match (m2_direction, m3_direction) {
        (PricingDirectionV1::Up, PricingDirectionV1::Down) => PricingRelationV1::FlipUpToDown,
        (PricingDirectionV1::Down, PricingDirectionV1::Up) => PricingRelationV1::FlipDownToUp,
        (PricingDirectionV1::Uncertain, PricingDirectionV1::Uncertain) => {
            PricingRelationV1::BothUncertain
        }
        (PricingDirectionV1::Uncertain, PricingDirectionV1::Up) => {
            PricingRelationV1::StrengtheningUp
        }
        (PricingDirectionV1::Uncertain, PricingDirectionV1::Down) => {
            PricingRelationV1::StrengtheningDown
        }
        (PricingDirectionV1::Up, PricingDirectionV1::Uncertain) => PricingRelationV1::WeakeningUp,
        (PricingDirectionV1::Down, PricingDirectionV1::Uncertain) => {
            PricingRelationV1::WeakeningDown
        }
        (PricingDirectionV1::Up, PricingDirectionV1::Up) => {
            classify_same_side(m2, m3, policy, PricingDirectionV1::Up)
        }
        (PricingDirectionV1::Down, PricingDirectionV1::Down) => {
            classify_same_side(m2, m3, policy, PricingDirectionV1::Down)
        }
    }
}

fn classify_same_side(
    m2: f64,
    m3: f64,
    policy: &JointShadowPolicyV1,
    direction: PricingDirectionV1,
) -> PricingRelationV1 {
    let delta = clamped_logit(m3) - clamped_logit(m2);
    let material = policy.material_logit_change;
    match direction {
        PricingDirectionV1::Up if delta + 1e-12 >= material => PricingRelationV1::StrengtheningUp,
        PricingDirectionV1::Up if delta - 1e-12 <= -material => PricingRelationV1::WeakeningUp,
        PricingDirectionV1::Up => PricingRelationV1::AlignedUp,
        PricingDirectionV1::Down if delta - 1e-12 <= -material => {
            PricingRelationV1::StrengtheningDown
        }
        PricingDirectionV1::Down if delta + 1e-12 >= material => PricingRelationV1::WeakeningDown,
        PricingDirectionV1::Down => PricingRelationV1::AlignedDown,
        PricingDirectionV1::Uncertain => unreachable!(),
    }
}

fn clamped_logit(probability: f64) -> f64 {
    let probability = probability.clamp(1e-12, 1.0 - 1e-12);
    (probability / (1.0 - probability)).ln()
}

pub fn classify_path_geometry(
    m2: Option<&PathPhaseInputV1>,
    m3: Option<&PathPhaseInputV1>,
    policy: &JointShadowPolicyV1,
) -> PathGeometryV1 {
    if policy.validate().is_err()
        || m2.is_some_and(|path| path.validate().is_err())
        || m3.is_some_and(|path| path.validate().is_err())
    {
        return PathGeometryV1::Invalid;
    }
    let (Some(m2), Some(m3)) = (m2, m3) else {
        return if m2.is_some() || m3.is_some() {
            PathGeometryV1::PhaseOnly
        } else {
            PathGeometryV1::Unavailable
        };
    };
    let m2_dominance = path_dominance(m2, policy.path_dominance_ratio);
    let m3_dominance = path_dominance(m3, policy.path_dominance_ratio);
    if matches!(
        (m2_dominance, m3_dominance),
        (PathDominance::Upper, PathDominance::Lower) | (PathDominance::Lower, PathDominance::Upper)
    ) {
        return PathGeometryV1::DominanceFlip;
    }
    let m2_width = m2.upper_bps[1] + m2.lower_bps[1];
    let m3_width = m3.upper_bps[1] + m3.lower_bps[1];
    if m3_width + 1e-12 >= m2_width * policy.path_dominance_ratio {
        return PathGeometryV1::Expanding;
    }
    if m2_width + 1e-12 >= m3_width * policy.path_dominance_ratio {
        return PathGeometryV1::Contracting;
    }
    if m3_width + 1e-12 >= policy.wide_path_p80_bps {
        return PathGeometryV1::WideTwoSided;
    }
    match m3_dominance {
        PathDominance::Upper => PathGeometryV1::UpperDominant,
        PathDominance::Lower => PathGeometryV1::LowerDominant,
        PathDominance::Neutral => PathGeometryV1::Symmetric,
    }
}

pub fn classify_strike_survival(
    direction: PricingDirectionV1,
    signed_distance_to_strike_bps: f64,
    path: Option<&PathPhaseInputV1>,
    policy: &JointShadowPolicyV1,
) -> StrikeSurvivalV1 {
    if direction == PricingDirectionV1::Uncertain {
        return StrikeSurvivalV1::DirectionUncertain;
    }
    let Some(path) = path else {
        return StrikeSurvivalV1::PathUnavailable;
    };
    if policy.validate().is_err()
        || path.validate().is_err()
        || !signed_distance_to_strike_bps.is_finite()
    {
        return StrikeSurvivalV1::Invalid;
    }
    let (margin, adverse) = match direction {
        PricingDirectionV1::Up => (signed_distance_to_strike_bps, path.lower_bps),
        PricingDirectionV1::Down => (-signed_distance_to_strike_bps, path.upper_bps),
        PricingDirectionV1::Uncertain => unreachable!(),
    };
    if margin <= 0.0 {
        return StrikeSurvivalV1::AlreadyWrongSide;
    }
    if margin > adverse[2] {
        StrikeSurvivalV1::ProtectedP95
    } else if margin > adverse[1] {
        StrikeSurvivalV1::ProtectedP80
    } else if margin > adverse[0] {
        StrikeSurvivalV1::FragileP50ToP80
    } else {
        StrikeSurvivalV1::ExposedInsideP50
    }
}

pub fn m2_signed_distance_bps(
    z_remaining: f64,
    m0_remaining_volatility_bps: f64,
) -> anyhow::Result<f64> {
    ensure!(
        z_remaining.is_finite()
            && m0_remaining_volatility_bps.is_finite()
            && m0_remaining_volatility_bps > 0.0,
        "invalid M2 strike-distance features"
    );
    Ok(z_remaining * m0_remaining_volatility_bps * (480.0_f64 / 600.0).sqrt())
}

pub fn m3_signed_distance_bps(feature_values: &[f64]) -> anyhow::Result<f64> {
    ensure!(
        feature_values.len() == 1 && feature_values[0].is_finite(),
        "invalid M3 strike-distance features"
    );
    Ok(feature_values[0])
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PathDominance {
    Upper,
    Lower,
    Neutral,
}

fn path_dominance(path: &PathPhaseInputV1, ratio: f64) -> PathDominance {
    let upper = path.upper_bps[1];
    let lower = path.lower_bps[1];
    if upper + 1e-12 >= lower * ratio {
        PathDominance::Upper
    } else if lower + 1e-12 >= upper * ratio {
        PathDominance::Lower
    } else {
        PathDominance::Neutral
    }
}
