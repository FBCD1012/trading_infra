use trading_system::research::{
    ten_minute_m2::M2Phase,
    ten_minute_m4::{
        M4DualHeadDatasetKind, M4RecoveredFeatures, M4RecoveryInputRow, M4RecoveryMethod,
        M4RecoveryQuality, build_m4_dual_head_datasets, build_m4_dual_head_datasets_with_weights,
        build_recovery_ledger, validate_m4_dual_head_dataset,
    },
};

#[test]
fn recovered_m3_distance_enters_only_the_blended_m3_head() {
    let ledger = build_recovery_ledger(&[
        input("exact", M2Phase::M2, M4RecoveryQuality::Exact),
        input("exact", M2Phase::M3, M4RecoveryQuality::Exact),
        input("recovered", M2Phase::M2, M4RecoveryQuality::Reconstructed),
        input("recovered", M2Phase::M3, M4RecoveryQuality::Partial),
    ])
    .unwrap();

    let pair = build_m4_dual_head_datasets(&ledger, 0.25).unwrap();

    assert_eq!(pair.exact_only.kind, M4DualHeadDatasetKind::ExactOnly);
    assert_eq!(pair.exact_only.rows.len(), 2);
    assert_eq!(pair.blended.kind, M4DualHeadDatasetKind::ExactPlusRecovered);
    let recovered_m3 = pair
        .blended
        .rows
        .iter()
        .find(|row| row.event_cluster_id == "recovered" && row.phase == M2Phase::M3)
        .expect("recovered M3 distance row");
    assert_eq!(recovered_m3.source_quality, M4RecoveryQuality::Partial);
    assert_eq!(recovered_m3.distance_to_strike_bps, Some(12.0));
    assert_eq!(recovered_m3.z_remaining, None);
    assert_eq!(recovered_m3.event_weight, 0.5);
    assert!(pair.blended.rows.iter().any(|row| {
        row.event_cluster_id == "recovered" && row.phase == M2Phase::M2 && row.event_weight == 0.5
    }));
    assert!(
        pair.exact_only
            .rows
            .iter()
            .all(|row| row.event_cluster_id == "exact")
    );
    validate_m4_dual_head_dataset(&pair.exact_only).unwrap();
    validate_m4_dual_head_dataset(&pair.blended).unwrap();
    assert!(!pair.exact_only.actionable && !pair.blended.actionable);
}

#[test]
fn phase_specific_weights_can_disable_m2_recovery_without_losing_m3() {
    let ledger = build_recovery_ledger(&[
        input("exact", M2Phase::M2, M4RecoveryQuality::Exact),
        input("exact", M2Phase::M3, M4RecoveryQuality::Exact),
        input("recovered", M2Phase::M2, M4RecoveryQuality::Reconstructed),
        input("recovered", M2Phase::M3, M4RecoveryQuality::Partial),
    ])
    .unwrap();

    let pair = build_m4_dual_head_datasets_with_weights(&ledger, 0.0, 0.25).unwrap();

    assert!(
        !pair
            .blended
            .rows
            .iter()
            .any(|row| { row.event_cluster_id == "recovered" && row.phase == M2Phase::M2 })
    );
    assert!(
        pair.blended
            .rows
            .iter()
            .any(|row| { row.event_cluster_id == "recovered" && row.phase == M2Phase::M3 })
    );
    assert_eq!(pair.blended.m2_recovery_weight, 0.0);
    assert_eq!(pair.blended.m3_recovery_weight, 0.25);
    assert_eq!(
        pair.blended.schema_version,
        "ten-minute-m4-dual-head-dataset.v3"
    );
}

#[test]
fn dual_head_dataset_weights_each_event_once_and_is_deterministic() {
    let ledger = build_recovery_ledger(&[
        input("mixed", M2Phase::M2, M4RecoveryQuality::Exact),
        input("mixed", M2Phase::M3, M4RecoveryQuality::Partial),
    ])
    .unwrap();

    let first = build_m4_dual_head_datasets(&ledger, 0.25).unwrap();
    let second = build_m4_dual_head_datasets(&ledger, 0.25).unwrap();

    assert_eq!(first, second);
    let weights = first
        .blended
        .rows
        .iter()
        .map(|row| row.event_weight)
        .collect::<Vec<_>>();
    assert_eq!(weights, vec![0.8, 0.2]);
    assert!((weights.iter().sum::<f64>() - 1.0).abs() < 1e-12);
    let disabled = build_m4_dual_head_datasets(&ledger, 0.0).unwrap();
    assert!(
        disabled
            .blended
            .rows
            .iter()
            .all(|row| row.source_quality == M4RecoveryQuality::Exact)
    );
}

fn input(event: &str, phase: M2Phase, quality: M4RecoveryQuality) -> M4RecoveryInputRow {
    let partial = quality == M4RecoveryQuality::Partial;
    M4RecoveryInputRow {
        event_cluster_id: event.to_string(),
        phase,
        observation_time_ms: if phase == M2Phase::M2 {
            1_120_000
        } else {
            1_180_000
        },
        target_settlement_ms: 1_600_000,
        actual_up: true,
        quality,
        method: if quality == M4RecoveryQuality::Exact {
            M4RecoveryMethod::RawCausalSnapshot
        } else {
            M4RecoveryMethod::FrozenProbabilityInversion
        },
        source_id: "fixture".to_string(),
        model_version: Some("fixture-model".to_string()),
        features: M4RecoveredFeatures {
            z_remaining: (!partial).then_some(1.5),
            price_change_60s_bps: (phase == M2Phase::M2).then_some(-0.5),
            distance_to_strike_bps: Some(12.0),
            remaining_volatility_bps: (!partial).then_some(20.0),
        },
        reason: partial.then(|| "missing_remaining_volatility".to_string()),
    }
}
