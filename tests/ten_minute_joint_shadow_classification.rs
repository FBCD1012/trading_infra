use trading_research::ten_minute_joint_shadow::{
    JointShadowPolicyV1, PricingDirectionV1, PricingRelationV1, classify_pricing_relation,
    pricing_direction,
};

#[test]
fn pricing_relation_covers_aligned_strengthening_weakening_and_flips() {
    let policy = policy();
    let cases = [
        (Some(0.70), Some(0.71), PricingRelationV1::AlignedUp),
        (Some(0.58), Some(0.72), PricingRelationV1::StrengtheningUp),
        (Some(0.72), Some(0.58), PricingRelationV1::WeakeningUp),
        (Some(0.30), Some(0.29), PricingRelationV1::AlignedDown),
        (Some(0.42), Some(0.28), PricingRelationV1::StrengtheningDown),
        (Some(0.28), Some(0.42), PricingRelationV1::WeakeningDown),
        (Some(0.62), Some(0.38), PricingRelationV1::FlipUpToDown),
        (Some(0.38), Some(0.62), PricingRelationV1::FlipDownToUp),
        (Some(0.50), Some(0.51), PricingRelationV1::BothUncertain),
        (Some(0.50), Some(0.62), PricingRelationV1::StrengtheningUp),
        (Some(0.62), Some(0.50), PricingRelationV1::WeakeningUp),
        (Some(0.50), Some(0.38), PricingRelationV1::StrengtheningDown),
        (Some(0.38), Some(0.50), PricingRelationV1::WeakeningDown),
        (Some(0.62), None, PricingRelationV1::M2Only),
        (None, Some(0.38), PricingRelationV1::M3Only),
        (None, None, PricingRelationV1::Unavailable),
    ];
    for (m2, m3, expected) in cases {
        assert_eq!(classify_pricing_relation(m2, m3, &policy), expected);
    }
}

#[test]
fn uncertainty_band_is_closed_and_outside_values_are_directional() {
    let policy = policy();
    assert_eq!(
        pricing_direction(0.45, &policy),
        PricingDirectionV1::Uncertain
    );
    assert_eq!(
        pricing_direction(0.55, &policy),
        PricingDirectionV1::Uncertain
    );
    assert_eq!(
        pricing_direction(0.449_999, &policy),
        PricingDirectionV1::Down
    );
    assert_eq!(
        pricing_direction(0.550_001, &policy),
        PricingDirectionV1::Up
    );
}

#[test]
fn material_logit_boundary_is_inclusive_and_zero_one_are_finite() {
    let mut policy = policy();
    let m2 = 0.60;
    let m3 = sigmoid(logit(m2) + policy.material_logit_change);
    assert_eq!(
        classify_pricing_relation(Some(m2), Some(m3), &policy),
        PricingRelationV1::StrengtheningUp
    );
    policy.material_logit_change += 1e-9;
    assert_eq!(
        classify_pricing_relation(Some(m2), Some(m3), &policy),
        PricingRelationV1::AlignedUp
    );
    assert_eq!(
        classify_pricing_relation(Some(0.0), Some(1.0), &policy),
        PricingRelationV1::FlipDownToUp
    );
}

#[test]
fn flipping_probabilities_and_order_yields_the_symmetric_relation() {
    let policy = policy();
    let pairs = [(0.58, 0.72), (0.72, 0.58), (0.62, 0.38), (0.50, 0.62)];
    for (m2, m3) in pairs {
        let original = classify_pricing_relation(Some(m2), Some(m3), &policy);
        let mirrored = classify_pricing_relation(Some(1.0 - m2), Some(1.0 - m3), &policy);
        assert_eq!(mirrored, mirror(original));
    }
}

fn policy() -> JointShadowPolicyV1 {
    JointShadowPolicyV1 {
        material_logit_change: 0.10,
        ..JointShadowPolicyV1::default()
    }
}

fn logit(p: f64) -> f64 {
    (p / (1.0 - p)).ln()
}

fn sigmoid(value: f64) -> f64 {
    1.0 / (1.0 + (-value).exp())
}

fn mirror(value: PricingRelationV1) -> PricingRelationV1 {
    match value {
        PricingRelationV1::AlignedUp => PricingRelationV1::AlignedDown,
        PricingRelationV1::AlignedDown => PricingRelationV1::AlignedUp,
        PricingRelationV1::StrengtheningUp => PricingRelationV1::StrengtheningDown,
        PricingRelationV1::StrengtheningDown => PricingRelationV1::StrengtheningUp,
        PricingRelationV1::WeakeningUp => PricingRelationV1::WeakeningDown,
        PricingRelationV1::WeakeningDown => PricingRelationV1::WeakeningUp,
        PricingRelationV1::FlipUpToDown => PricingRelationV1::FlipDownToUp,
        PricingRelationV1::FlipDownToUp => PricingRelationV1::FlipUpToDown,
        other => other,
    }
}
