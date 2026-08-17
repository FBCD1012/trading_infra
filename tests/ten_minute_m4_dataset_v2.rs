use trading_system::research::{
    ten_minute_m2::M2Phase,
    ten_minute_m4::{
        M4RecoveredFeatures, M4RecoveryDatasetKind, M4RecoveryInputRow, M4RecoveryMethod,
        M4RecoveryQuality, build_recovery_ledger, materialize_m4_recovery_datasets,
        validate_m4_recovery_dataset,
    },
};

#[test]
fn exact_only_and_blended_datasets_keep_source_quality_separate() {
    let ledger = build_recovery_ledger(&[
        input("exact", M2Phase::M2, M4RecoveryQuality::Exact),
        input("exact", M2Phase::M3, M4RecoveryQuality::Exact),
        input("recovered", M2Phase::M2, M4RecoveryQuality::Reconstructed),
        partial("partial", M2Phase::M3),
    ])
    .unwrap();

    let datasets = materialize_m4_recovery_datasets(&ledger, 0.5).unwrap();

    assert_eq!(datasets.exact_only.kind, M4RecoveryDatasetKind::ExactOnly);
    assert_eq!(datasets.exact_only.independent_events, 1);
    assert_eq!(datasets.exact_only.rows.len(), 2);
    assert!(
        datasets
            .exact_only
            .rows
            .iter()
            .all(|row| row.source_quality == M4RecoveryQuality::Exact)
    );
    assert_eq!(
        datasets.blended.kind,
        M4RecoveryDatasetKind::ExactPlusReconstructed
    );
    assert_eq!(datasets.blended.independent_events, 2);
    assert_eq!(datasets.blended.rows.len(), 3);
    assert!(datasets.blended.rows.iter().any(|row| {
        row.event_cluster_id == "recovered"
            && row.source_quality == M4RecoveryQuality::Reconstructed
            && row.baseline_distance_to_strike_bps.is_none()
    }));
    assert!(
        datasets
            .blended
            .rows
            .iter()
            .all(|row| row.event_cluster_id != "partial")
    );
    validate_m4_recovery_dataset(&datasets.exact_only).unwrap();
    validate_m4_recovery_dataset(&datasets.blended).unwrap();
}

#[test]
fn reconstruction_discount_is_applied_before_event_weight_normalization() {
    let ledger = build_recovery_ledger(&[
        input("mixed", M2Phase::M2, M4RecoveryQuality::Exact),
        input("mixed", M2Phase::M3, M4RecoveryQuality::Reconstructed),
        input(
            "recovered-only",
            M2Phase::M2,
            M4RecoveryQuality::Reconstructed,
        ),
    ])
    .unwrap();
    let dataset = materialize_m4_recovery_datasets(&ledger, 0.5)
        .unwrap()
        .blended;

    let mixed = dataset
        .rows
        .iter()
        .filter(|row| row.event_cluster_id == "mixed")
        .collect::<Vec<_>>();
    let exact = mixed
        .iter()
        .find(|row| row.source_quality == M4RecoveryQuality::Exact)
        .unwrap();
    let reconstructed = mixed
        .iter()
        .find(|row| row.source_quality == M4RecoveryQuality::Reconstructed)
        .unwrap();
    assert!((exact.event_weight - 2.0 / 3.0).abs() < 1e-12);
    assert!((reconstructed.event_weight - 1.0 / 3.0).abs() < 1e-12);
    assert!((mixed.iter().map(|row| row.event_weight).sum::<f64>() - 1.0).abs() < 1e-12);
    assert_eq!(
        dataset
            .rows
            .iter()
            .find(|row| row.event_cluster_id == "recovered-only")
            .unwrap()
            .event_weight,
        1.0
    );
}

#[test]
fn recovery_dataset_identity_is_deterministic_and_rejects_invalid_discount() {
    let ledger = build_recovery_ledger(&[
        input("a", M2Phase::M2, M4RecoveryQuality::Exact),
        input("b", M2Phase::M2, M4RecoveryQuality::Reconstructed),
    ])
    .unwrap();
    let first = materialize_m4_recovery_datasets(&ledger, 0.5).unwrap();
    let second = materialize_m4_recovery_datasets(&ledger, 0.5).unwrap();
    assert_eq!(first, second);
    assert!(first.exact_only.dataset_sha256.starts_with("sha256:"));
    assert!(first.blended.dataset_sha256.starts_with("sha256:"));
    assert!(materialize_m4_recovery_datasets(&ledger, 0.0).is_err());
    assert!(materialize_m4_recovery_datasets(&ledger, 1.0).is_err());
}

fn input(event: &str, phase: M2Phase, quality: M4RecoveryQuality) -> M4RecoveryInputRow {
    let exact = quality == M4RecoveryQuality::Exact;
    M4RecoveryInputRow {
        event_cluster_id: event.to_string(),
        phase,
        observation_time_ms: 1_800_000_000_000 + phase.elapsed_ms(),
        target_settlement_ms: 1_800_000_600_000,
        actual_up: event != "b",
        quality,
        method: if exact {
            M4RecoveryMethod::RawCausalSnapshot
        } else {
            M4RecoveryMethod::FrozenProbabilityInversion
        },
        source_id: if exact { "raw" } else { "future-oos" }.to_string(),
        model_version: (!exact).then(|| "frozen-model".to_string()),
        features: M4RecoveredFeatures {
            z_remaining: Some(if event == "b" { -1.0 } else { 1.0 }),
            price_change_60s_bps: Some(0.25),
            distance_to_strike_bps: exact
                .then_some(10.0)
                .or_else(|| (phase == M2Phase::M3).then_some(10.0)),
            remaining_volatility_bps: exact
                .then_some(20.0)
                .or_else(|| (phase == M2Phase::M3).then_some(20.0)),
        },
        reason: None,
    }
}

fn partial(event: &str, phase: M2Phase) -> M4RecoveryInputRow {
    M4RecoveryInputRow {
        event_cluster_id: event.to_string(),
        phase,
        observation_time_ms: 1_800_000_000_000 + phase.elapsed_ms(),
        target_settlement_ms: 1_800_000_600_000,
        actual_up: true,
        quality: M4RecoveryQuality::Partial,
        method: M4RecoveryMethod::FrozenProbabilityInversion,
        source_id: "future-oos".to_string(),
        model_version: Some("frozen-model".to_string()),
        features: M4RecoveredFeatures {
            distance_to_strike_bps: Some(10.0),
            ..M4RecoveredFeatures::default()
        },
        reason: Some("missing_remaining_volatility".to_string()),
    }
}
