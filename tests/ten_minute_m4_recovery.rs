use trading_system::research::{
    ten_minute_m2::M2Phase,
    ten_minute_m4::{
        M4RecoveredFeatures, M4RecoveryInputRow, M4RecoveryMethod, M4RecoveryQuality,
        build_recovery_ledger,
    },
};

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
