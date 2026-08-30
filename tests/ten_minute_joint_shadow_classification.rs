use trading_research::ten_minute_joint_shadow::{
    JointShadowPolicyV1, PathGeometryV1, PathPhaseInputV1, PricingDirectionV1, PricingRelationV1,
    StrikeSurvivalV1, classify_path_geometry, classify_pricing_relation, classify_strike_survival,
    m2_signed_distance_bps, m3_signed_distance_bps, pricing_direction,
};
use trading_research::ten_minute_path_risk_v2::{PathRiskV2Phase, VolatilityRegimeV1};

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

#[test]
fn path_geometry_covers_phase_shape_and_transition_states() {
    let mut policy = policy();
    policy.path_dominance_ratio = 1.5;
    policy.wide_path_p80_bps = 40.0;
    let symmetric = path(PathRiskV2Phase::M3, [4.0, 10.0, 20.0], [5.0, 11.0, 21.0]);
    let upper = path(PathRiskV2Phase::M3, [8.0, 18.0, 30.0], [4.0, 10.0, 20.0]);
    let lower = path(PathRiskV2Phase::M3, [4.0, 10.0, 20.0], [8.0, 18.0, 30.0]);
    let wide = path(PathRiskV2Phase::M3, [10.0, 24.0, 40.0], [9.0, 22.0, 38.0]);

    assert_eq!(
        classify_path_geometry(None, None, &policy),
        PathGeometryV1::Unavailable
    );
    assert_eq!(
        classify_path_geometry(None, Some(&upper), &policy),
        PathGeometryV1::PhaseOnly
    );
    assert_eq!(
        classify_path_geometry(Some(&symmetric), Some(&symmetric), &policy),
        PathGeometryV1::Symmetric
    );
    assert_eq!(
        classify_path_geometry(Some(&upper), Some(&lower), &policy),
        PathGeometryV1::DominanceFlip
    );
    assert_eq!(
        classify_path_geometry(Some(&symmetric), Some(&wide), &policy),
        PathGeometryV1::Expanding
    );
    assert_eq!(
        classify_path_geometry(Some(&wide), Some(&symmetric), &policy),
        PathGeometryV1::Contracting
    );
    assert_eq!(
        classify_path_geometry(Some(&wide), Some(&wide), &policy),
        PathGeometryV1::WideTwoSided
    );
    assert_eq!(
        classify_path_geometry(Some(&upper), Some(&upper), &policy),
        PathGeometryV1::UpperDominant
    );
    assert_eq!(
        classify_path_geometry(Some(&lower), Some(&lower), &policy),
        PathGeometryV1::LowerDominant
    );
}

#[test]
fn path_geometry_rejects_invalid_quantiles_and_uses_inclusive_thresholds() {
    let mut policy = policy();
    policy.path_dominance_ratio = 2.0;
    policy.wide_path_p80_bps = 40.0;
    let exact_upper = path(PathRiskV2Phase::M3, [5.0, 20.0, 30.0], [5.0, 10.0, 20.0]);
    let exact_wide = path(PathRiskV2Phase::M3, [5.0, 20.0, 30.0], [5.0, 20.0, 30.0]);
    assert_eq!(
        classify_path_geometry(Some(&exact_upper), Some(&exact_upper), &policy),
        PathGeometryV1::UpperDominant
    );
    assert_eq!(
        classify_path_geometry(Some(&exact_wide), Some(&exact_wide), &policy),
        PathGeometryV1::WideTwoSided
    );

    let invalid = path(PathRiskV2Phase::M3, [5.0, 4.0, 30.0], [5.0, 10.0, 20.0]);
    assert_eq!(
        classify_path_geometry(Some(&invalid), Some(&invalid), &policy),
        PathGeometryV1::Invalid
    );
}

#[test]
fn strike_survival_covers_every_band_and_is_direction_symmetric() {
    let policy = policy();
    let forecast = path(PathRiskV2Phase::M3, [4.0, 10.0, 20.0], [5.0, 12.0, 24.0]);
    let up_cases = [
        (25.0, StrikeSurvivalV1::ProtectedP95),
        (24.0, StrikeSurvivalV1::ProtectedP80),
        (13.0, StrikeSurvivalV1::ProtectedP80),
        (12.0, StrikeSurvivalV1::FragileP50ToP80),
        (6.0, StrikeSurvivalV1::FragileP50ToP80),
        (5.0, StrikeSurvivalV1::ExposedInsideP50),
        (0.1, StrikeSurvivalV1::ExposedInsideP50),
        (0.0, StrikeSurvivalV1::AlreadyWrongSide),
        (-1.0, StrikeSurvivalV1::AlreadyWrongSide),
    ];
    for (margin, expected) in up_cases {
        assert_eq!(
            classify_strike_survival(PricingDirectionV1::Up, margin, Some(&forecast), &policy),
            expected
        );
    }

    let mirrored = path(PathRiskV2Phase::M3, [5.0, 12.0, 24.0], [4.0, 10.0, 20.0]);
    for (margin, expected) in up_cases {
        assert_eq!(
            classify_strike_survival(PricingDirectionV1::Down, -margin, Some(&mirrored), &policy),
            expected
        );
    }
    assert_eq!(
        classify_strike_survival(PricingDirectionV1::Uncertain, 9.0, Some(&forecast), &policy),
        StrikeSurvivalV1::DirectionUncertain
    );
    assert_eq!(
        classify_strike_survival(PricingDirectionV1::Up, 9.0, None, &policy),
        StrikeSurvivalV1::PathUnavailable
    );
}

#[test]
fn phase_distance_reconstruction_matches_frozen_feature_contracts() {
    let distance = m2_signed_distance_bps(2.0, 10.0).unwrap();
    assert!((distance - 2.0 * 10.0 * (480.0_f64 / 600.0).sqrt()).abs() < 1e-12);
    assert_eq!(m3_signed_distance_bps(&[7.25]).unwrap(), 7.25);
    assert!(m2_signed_distance_bps(f64::NAN, 10.0).is_err());
    assert!(m2_signed_distance_bps(2.0, 0.0).is_err());
    assert!(m3_signed_distance_bps(&[]).is_err());
    assert!(m3_signed_distance_bps(&[1.0, 2.0]).is_err());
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

fn path(phase: PathRiskV2Phase, upper_bps: [f64; 3], lower_bps: [f64; 3]) -> PathPhaseInputV1 {
    PathPhaseInputV1 {
        phase,
        source_identity_sha256: "sha256:path-test".into(),
        observation_time_ms: match phase {
            PathRiskV2Phase::M2 => 120_000,
            PathRiskV2Phase::M3 => 180_000,
        },
        target_settlement_ms: 600_000,
        predicted_scale_bps: 5.0,
        regime: VolatilityRegimeV1::Low,
        upper_bps,
        lower_bps,
        actionable: false,
    }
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
