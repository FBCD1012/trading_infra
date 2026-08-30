use serde::{Deserialize, Serialize};

use super::JointShadowPolicyV1;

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
