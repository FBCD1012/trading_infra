use trading_system::research::{
    ten_minute_m2::{
        FrozenM2ProbabilityModel, M2Candidate, M2ModelState, M2ModelTrainingSummary, M2Phase,
    },
    ten_minute_m4::{
        M3V3BaselineArtifact, M4DatasetRow, M4FrozenBaselines, score_m4_matched_baselines,
    },
};

#[test]
fn matched_baselines_use_only_the_correct_phase_and_identical_keys() {
    let raw_m3_version = "m3_distance_shadow.v2-test";
    let baselines = M4FrozenBaselines {
        m2_z: model(M2Candidate::M2ZOnly, logit(0.60), "m2-z"),
        m2_momentum: model(M2Candidate::M2ZMomentum, logit(0.70), "m2-momentum"),
        m3_raw: model(M2Candidate::M3DistanceShadow, logit(0.40), raw_m3_version),
        m3_v3: M3V3BaselineArtifact::new(
            "sha256:source",
            raw_m3_version,
            500,
            100,
            logit(0.80) - logit(0.40),
            1.0,
            1e-6,
        )
        .unwrap(),
    };
    let rows = vec![
        row("event-a", M2Phase::M2, 1_000),
        row("event-a", M2Phase::M3, 1_000),
        row("event-b", M2Phase::M2, 2_000),
        row("event-b", M2Phase::M3, 2_000),
    ];
    let scores = score_m4_matched_baselines(&rows, &baselines).unwrap();

    let keys = |values: &[trading_system::research::ten_minute_m4::M4ScoredRow]| {
        values
            .iter()
            .map(|row| (row.event_cluster_id.clone(), row.phase))
            .collect::<Vec<_>>()
    };
    assert_eq!(keys(&scores.primary), keys(&scores.m2_momentum_composite));
    assert_eq!(keys(&scores.primary), keys(&scores.v3_composite));
    for row in &scores.primary {
        let expected = if row.phase == M2Phase::M2 { 0.60 } else { 0.40 };
        assert!((row.up_probability - expected).abs() < 1e-12);
    }
    for row in &scores.m2_momentum_composite {
        let expected = if row.phase == M2Phase::M2 { 0.70 } else { 0.40 };
        assert!((row.up_probability - expected).abs() < 1e-12);
    }
    for row in &scores.v3_composite {
        let expected = if row.phase == M2Phase::M2 { 0.60 } else { 0.80 };
        assert!((row.up_probability - expected).abs() < 1e-12);
    }
}

#[test]
fn v3_is_not_an_m4_feature_target_or_weight() {
    let serialized = serde_json::to_string(&row("event", M2Phase::M3, 1_000)).unwrap();
    assert!(!serialized.contains("v3_probability"));
    assert!(!serialized.contains("platt"));
    assert!(!serialized.contains("calibrated"));
}

fn model(candidate: M2Candidate, intercept: f64, version: &str) -> FrozenM2ProbabilityModel {
    let width = match candidate {
        M2Candidate::M2ZOnly | M2Candidate::M3DistanceShadow => 1,
        M2Candidate::M2ZMomentum => 2,
    };
    FrozenM2ProbabilityModel {
        schema_version: "ten-minute-m2-probability-model.v2".to_string(),
        model_version: version.to_string(),
        protocol_hash: "protocol".to_string(),
        candidate,
        trained_through_ms: 500,
        feature_names: match candidate {
            M2Candidate::M2ZOnly => vec!["z_remaining".to_string()],
            M2Candidate::M2ZMomentum => {
                vec![
                    "z_remaining".to_string(),
                    "price_change_60s_bps".to_string(),
                ]
            }
            M2Candidate::M3DistanceShadow => vec!["distance_to_strike_bps".to_string()],
        },
        feature_means: vec![0.0; width],
        feature_scales: vec![1.0; width],
        coefficients: [vec![intercept], vec![0.0; width]].concat(),
        l2_penalty: 0.01,
        training_summary: M2ModelTrainingSummary {
            independent_events: 100,
            rows: 100,
            up_events: 50,
            up_rate: 0.5,
        },
        state: M2ModelState::CollectingOos,
        blockers: vec![],
        actionable: false,
    }
}

fn row(event: &str, phase: M2Phase, target: i64) -> M4DatasetRow {
    let phase_m3 = f64::from(phase == M2Phase::M3);
    M4DatasetRow {
        event_cluster_id: event.to_string(),
        phase,
        observation_time_ms: target - 100,
        target_settlement_ms: target,
        features: [0.0, 0.0, phase_m3, 0.0, 0.0, 0.0],
        baseline_distance_to_strike_bps: Some(0.0),
        actual_up: true,
        event_weight: 0.5,
        session: "us".to_string(),
        volatility_regime: "low".to_string(),
        actionable: false,
    }
}

fn logit(probability: f64) -> f64 {
    (probability / (1.0 - probability)).ln()
}
