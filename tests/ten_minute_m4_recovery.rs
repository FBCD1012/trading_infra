use trading_system::research::{
    ten_minute_m2::{
        FrozenM2ProbabilityModel, M2Candidate, M2ModelState, M2ModelTrainingSummary, M2Phase,
    },
    ten_minute_m4::{
        M4RecoveredFeatures, M4RecoveryHead, M4RecoveryInputRow, M4RecoveryMethod,
        M4RecoveryQuality, build_recovery_ledger, recover_frozen_probability_features,
        recovery_row_is_trainable_for_head,
    },
};

#[test]
fn m3_distance_recovery_is_trainable_only_for_the_m3_head() {
    let mut m3 = input(
        "event-m3",
        M2Phase::M3,
        M4RecoveryQuality::Partial,
        M4RecoveryMethod::FrozenProbabilityInversion,
        "future-oos",
        M4RecoveredFeatures {
            z_remaining: None,
            price_change_60s_bps: None,
            distance_to_strike_bps: Some(14.0),
            remaining_volatility_bps: None,
        },
    );
    m3.reason = Some("missing_remaining_volatility".to_string());
    let mut rejected = input(
        "event-rejected",
        M2Phase::M3,
        M4RecoveryQuality::Rejected,
        M4RecoveryMethod::Unavailable,
        "future-oos",
        M4RecoveredFeatures::default(),
    );
    rejected.reason = Some("unavailable".to_string());
    let ledger = build_recovery_ledger(&[m3, rejected]).unwrap();
    let recovered = ledger
        .rows
        .iter()
        .find(|row| row.event_cluster_id == "event-m3")
        .unwrap();
    let rejected = ledger
        .rows
        .iter()
        .find(|row| row.event_cluster_id == "event-rejected")
        .unwrap();

    assert!(recovery_row_is_trainable_for_head(
        recovered,
        M4RecoveryHead::M3Distance
    ));
    assert!(!recovery_row_is_trainable_for_head(
        recovered,
        M4RecoveryHead::M2ZMomentum
    ));
    assert!(!recovery_row_is_trainable_for_head(
        rejected,
        M4RecoveryHead::M3Distance
    ));
}

#[test]
fn recovery_ledger_prefers_exact_and_never_promotes_reconstructed_quality() {
    let reconstructed = input(
        "event-a",
        M2Phase::M2,
        M4RecoveryQuality::Reconstructed,
        M4RecoveryMethod::FrozenProbabilityInversion,
        "future-oos",
        features(1.0, Some(2.0), 10.0, 20.0),
    );
    let exact = input(
        "event-a",
        M2Phase::M2,
        M4RecoveryQuality::Exact,
        M4RecoveryMethod::RawCausalSnapshot,
        "microstructure-archive",
        features(1.0, Some(2.0), 10.0, 20.0),
    );

    let ledger = build_recovery_ledger(&[reconstructed, exact]).expect("recovery ledger");

    assert_eq!(ledger.audit.known_events, 1);
    assert_eq!(ledger.audit.known_event_phases, 1);
    assert_eq!(ledger.audit.exact_event_phases, 1);
    assert_eq!(ledger.audit.reconstructed_event_phases, 0);
    assert_eq!(ledger.audit.trainable_event_phases, 1);
    assert_eq!(ledger.rows.len(), 1);
    assert_eq!(ledger.rows[0].quality, M4RecoveryQuality::Exact);
    assert_eq!(ledger.rows[0].source_ids.len(), 2);
    assert!(ledger.rows[0].included_in_training);
}

#[test]
fn recovery_ledger_deduplicates_identical_exact_rows() {
    let first = input(
        "event-a",
        M2Phase::M2,
        M4RecoveryQuality::Exact,
        M4RecoveryMethod::RawCausalSnapshot,
        "archive-a",
        features(1.0, Some(2.0), 10.0, 20.0),
    );
    let mut second = first.clone();
    second.source_id = "archive-b".to_string();

    let ledger = build_recovery_ledger(&[second, first]).expect("deduplicated ledger");

    assert_eq!(ledger.rows.len(), 1);
    assert_eq!(ledger.rows[0].source_ids, vec!["archive-a", "archive-b"]);
    assert_eq!(ledger.audit.duplicate_input_rows, 1);
}

#[test]
fn recovery_ledger_rejects_the_whole_event_on_conflicting_exact_rows() {
    let m2 = input(
        "event-a",
        M2Phase::M2,
        M4RecoveryQuality::Exact,
        M4RecoveryMethod::RawCausalSnapshot,
        "archive-a",
        features(1.0, Some(2.0), 10.0, 20.0),
    );
    let mut conflicting = m2.clone();
    conflicting.source_id = "archive-b".to_string();
    conflicting.features.z_remaining = Some(9.0);
    let m3 = input(
        "event-a",
        M2Phase::M3,
        M4RecoveryQuality::Exact,
        M4RecoveryMethod::RawCausalSnapshot,
        "archive-a",
        features(1.5, Some(1.0), 12.0, 18.0),
    );

    let ledger = build_recovery_ledger(&[m2, conflicting, m3]).expect("audited rejection");

    assert_eq!(ledger.audit.known_events, 1);
    assert_eq!(ledger.audit.rejected_events, 1);
    assert_eq!(ledger.audit.trainable_event_phases, 0);
    assert_eq!(ledger.rows.len(), 2);
    assert!(ledger.rows.iter().all(|row| {
        row.quality == M4RecoveryQuality::Rejected
            && !row.included_in_training
            && row.reason.as_deref() == Some("conflicting_exact_sources")
    }));
}

#[test]
fn recovery_ledger_audits_partial_and_rejected_events_instead_of_dropping_them() {
    let mut partial = input(
        "event-partial",
        M2Phase::M3,
        M4RecoveryQuality::Partial,
        M4RecoveryMethod::FrozenProbabilityInversion,
        "future-oos",
        M4RecoveredFeatures {
            z_remaining: None,
            price_change_60s_bps: None,
            distance_to_strike_bps: Some(12.0),
            remaining_volatility_bps: None,
        },
    );
    partial.reason = Some("missing_remaining_volatility".to_string());
    let mut rejected = input(
        "event-rejected",
        M2Phase::M2,
        M4RecoveryQuality::Rejected,
        M4RecoveryMethod::Unavailable,
        "legacy-index",
        M4RecoveredFeatures::default(),
    );
    rejected.reason = Some("missing_model_artifact".to_string());

    let ledger = build_recovery_ledger(&[partial, rejected]).expect("audited ledger");

    assert_eq!(ledger.audit.known_events, 2);
    assert_eq!(ledger.audit.known_event_phases, 2);
    assert_eq!(ledger.audit.partial_event_phases, 1);
    assert_eq!(ledger.audit.rejected_event_phases, 1);
    assert_eq!(ledger.audit.trainable_event_phases, 0);
    assert_eq!(ledger.rows.len(), 2);
    assert!(ledger.rows.iter().all(|row| !row.included_in_training));
    assert_eq!(
        ledger.audit.reason_counts["missing_remaining_volatility"],
        1
    );
    assert_eq!(ledger.audit.reason_counts["missing_model_artifact"], 1);
}

#[test]
fn frozen_probability_inversion_recovers_m2_z_and_momentum_with_replay_validation() {
    let z_model = model(M2Candidate::M2ZOnly, vec![0.2, 1.5], vec![0.5], vec![2.0]);
    let momentum_model = model(
        M2Candidate::M2ZMomentum,
        vec![-0.1, 0.8, -1.2],
        vec![0.5, 3.0],
        vec![2.0, 4.0],
    );
    let z = 2.5;
    let momentum = -5.0;
    let z_probability = logistic(0.2 + 1.5 * (z - 0.5) / 2.0);
    let momentum_probability =
        logistic(-0.1 + 0.8 * (z - 0.5) / 2.0 - 1.2 * (momentum - 3.0) / 4.0);

    let recovered_z = recover_frozen_probability_features(
        &z_model,
        &z_model.model_version,
        z_probability,
        None,
        None,
        1e-12,
    )
    .expect("recover z");
    let recovered_momentum = recover_frozen_probability_features(
        &momentum_model,
        &momentum_model.model_version,
        momentum_probability,
        recovered_z.features.z_remaining,
        None,
        1e-12,
    )
    .expect("recover momentum");

    assert_eq!(recovered_z.quality, M4RecoveryQuality::Reconstructed);
    assert!((recovered_z.features.z_remaining.unwrap() - z).abs() < 1e-10);
    assert_eq!(recovered_momentum.quality, M4RecoveryQuality::Reconstructed);
    assert!((recovered_momentum.features.z_remaining.unwrap() - z).abs() < 1e-10);
    assert!((recovered_momentum.features.price_change_60s_bps.unwrap() - momentum).abs() < 1e-10);
    assert!(recovered_z.replay_residual <= 1e-12);
    assert!(recovered_momentum.replay_residual <= 1e-12);
}

#[test]
fn frozen_probability_inversion_keeps_m3_partial_without_remaining_volatility() {
    let model = model(
        M2Candidate::M3DistanceShadow,
        vec![0.3, 0.5],
        vec![10.0],
        vec![4.0],
    );
    let distance = 18.0;
    let probability = logistic(0.3 + 0.5 * (distance - 10.0) / 4.0);

    let partial = recover_frozen_probability_features(
        &model,
        &model.model_version,
        probability,
        None,
        None,
        1e-12,
    )
    .expect("recover direct M3 distance");
    assert_eq!(partial.quality, M4RecoveryQuality::Partial);
    assert_eq!(
        partial.reason.as_deref(),
        Some("missing_remaining_volatility")
    );
    assert!((partial.features.distance_to_strike_bps.unwrap() - distance).abs() < 1e-10);
    assert!(partial.features.z_remaining.is_none());

    let complete = recover_frozen_probability_features(
        &model,
        &model.model_version,
        probability,
        None,
        Some(20.0),
        1e-12,
    )
    .expect("recover normalized M3 distance");
    let expected_z = distance / (20.0 * (420.0_f64 / 600.0).sqrt());
    assert_eq!(complete.quality, M4RecoveryQuality::Reconstructed);
    assert!((complete.features.z_remaining.unwrap() - expected_z).abs() < 1e-10);
}

#[test]
fn frozen_probability_inversion_rejects_unverifiable_inputs() {
    let valid_model = model(M2Candidate::M2ZOnly, vec![0.0, 1.0], vec![0.0], vec![1.0]);
    assert!(
        recover_frozen_probability_features(
            &valid_model,
            "wrong-model-version",
            0.6,
            None,
            None,
            1e-12,
        )
        .is_err()
    );
    assert!(
        recover_frozen_probability_features(
            &valid_model,
            &valid_model.model_version,
            1.0,
            None,
            None,
            1e-12,
        )
        .is_err()
    );
    let zero_coefficient = model(M2Candidate::M2ZOnly, vec![0.0, 0.0], vec![0.0], vec![1.0]);
    assert!(
        recover_frozen_probability_features(
            &zero_coefficient,
            &zero_coefficient.model_version,
            0.6,
            None,
            None,
            1e-12,
        )
        .is_err()
    );
}

fn input(
    event: &str,
    phase: M2Phase,
    quality: M4RecoveryQuality,
    method: M4RecoveryMethod,
    source: &str,
    features: M4RecoveredFeatures,
) -> M4RecoveryInputRow {
    let phase_offset = if phase == M2Phase::M2 {
        120_000
    } else {
        180_000
    };
    M4RecoveryInputRow {
        event_cluster_id: event.to_string(),
        phase,
        observation_time_ms: 1_000_000 + phase_offset,
        target_settlement_ms: 1_600_000,
        actual_up: true,
        quality,
        method,
        source_id: source.to_string(),
        model_version: None,
        features,
        reason: None,
    }
}

fn features(
    z_remaining: f64,
    momentum: Option<f64>,
    distance: f64,
    volatility: f64,
) -> M4RecoveredFeatures {
    M4RecoveredFeatures {
        z_remaining: Some(z_remaining),
        price_change_60s_bps: momentum,
        distance_to_strike_bps: Some(distance),
        remaining_volatility_bps: Some(volatility),
    }
}

fn model(
    candidate: M2Candidate,
    coefficients: Vec<f64>,
    feature_means: Vec<f64>,
    feature_scales: Vec<f64>,
) -> FrozenM2ProbabilityModel {
    FrozenM2ProbabilityModel {
        schema_version: "ten-minute-m2-probability-model.v2".to_string(),
        model_version: format!("{}-fixture", candidate.name()),
        protocol_hash: "fixture-protocol".to_string(),
        candidate,
        trained_through_ms: 1,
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
        feature_means,
        feature_scales,
        coefficients,
        l2_penalty: 0.01,
        training_summary: M2ModelTrainingSummary {
            independent_events: 100,
            rows: 100,
            up_events: 50,
            up_rate: 0.5,
        },
        state: M2ModelState::CollectingOos,
        blockers: vec!["fixture".to_string()],
        actionable: false,
    }
}

fn logistic(logit: f64) -> f64 {
    1.0 / (1.0 + (-logit).exp())
}
