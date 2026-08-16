use std::path::PathBuf;

use trading_system::research::{
    ten_minute_m2::{M2DatasetRow, M2Phase},
    ten_minute_m4::{
        M4_DATASET_SCHEMA_VERSION, M4_FEATURE_NAMES, M4SourceFile, M4SourceProvenance,
        build_m4_dataset_from_m2_rows, validate_m4_dataset,
    },
};

#[test]
fn feature_contract_and_event_weights_are_frozen() {
    let rows = vec![
        row("paired", M2Phase::M2, 1_000, 2.0, Some(3.0), true),
        row("single", M2Phase::M2, 2_000, -1.0, None, false),
        row("paired", M2Phase::M3, 1_000, 4.0, Some(-2.0), true),
    ];

    let dataset = build_m4_dataset_from_m2_rows(&rows, provenance()).expect("build M4 dataset");

    assert_eq!(dataset.schema_version, M4_DATASET_SCHEMA_VERSION);
    assert_eq!(dataset.feature_names, M4_FEATURE_NAMES);
    assert!(!dataset.actionable);
    assert_eq!(dataset.rows.len(), 3);

    let paired: Vec<_> = dataset
        .rows
        .iter()
        .filter(|row| row.event_cluster_id == "paired")
        .collect();
    assert_eq!(paired.len(), 2);
    assert!((paired.iter().map(|row| row.event_weight).sum::<f64>() - 1.0).abs() < 1e-12);
    assert!(
        paired
            .iter()
            .all(|row| (row.event_weight - 0.5).abs() < 1e-12)
    );

    let m2 = paired.iter().find(|row| row.phase == M2Phase::M2).unwrap();
    assert_eq!(m2.features, [2.0, 3.0, 0.0, 0.0, 0.0, 0.0]);
    let m3 = paired.iter().find(|row| row.phase == M2Phase::M3).unwrap();
    assert_eq!(m3.features, [4.0, -2.0, 1.0, 4.0, -2.0, 0.0]);

    let missing = dataset
        .rows
        .iter()
        .find(|row| row.event_cluster_id == "single")
        .unwrap();
    assert_eq!(missing.features, [-1.0, 0.0, 0.0, 0.0, 0.0, 1.0]);
    assert_eq!(missing.event_weight, 1.0);
    assert!(dataset.rows.iter().all(|row| !row.actionable));
    validate_m4_dataset(&dataset).expect("valid dataset");
}

#[test]
fn identical_duplicates_are_idempotent_and_hash_is_deterministic() {
    let m2 = row("event", M2Phase::M2, 1_000, 1.0, Some(2.0), true);
    let m3 = row("event", M2Phase::M3, 1_000, 2.0, Some(4.0), true);
    let one = build_m4_dataset_from_m2_rows(&[m2.clone(), m3.clone()], provenance()).unwrap();
    let duplicated =
        build_m4_dataset_from_m2_rows(&[m3.clone(), m2.clone(), m2, m3], provenance()).unwrap();

    assert_eq!(one, duplicated);
    assert!(one.dataset_sha256.starts_with("sha256:"));
}

#[test]
fn conflicting_duplicate_or_event_label_is_rejected() {
    let original = row("event", M2Phase::M2, 1_000, 1.0, Some(2.0), true);
    let mut conflicting_duplicate = original.clone();
    conflicting_duplicate.z_remaining = 99.0;
    assert!(
        build_m4_dataset_from_m2_rows(&[original.clone(), conflicting_duplicate], provenance())
            .is_err()
    );

    let conflicting_label = row("event", M2Phase::M3, 1_000, 2.0, Some(3.0), false);
    assert!(build_m4_dataset_from_m2_rows(&[original, conflicting_label], provenance()).is_err());
}

#[test]
fn non_causal_or_non_finite_rows_are_rejected() {
    let mut non_causal = row("event", M2Phase::M2, 1_000, 1.0, None, true);
    non_causal.observation_time_ms = non_causal.target_settlement_ms;
    assert!(build_m4_dataset_from_m2_rows(&[non_causal], provenance()).is_err());

    let mut non_finite = row("event", M2Phase::M2, 1_000, 1.0, None, true);
    non_finite.z_remaining = f64::NAN;
    assert!(build_m4_dataset_from_m2_rows(&[non_finite], provenance()).is_err());
}

fn provenance() -> M4SourceProvenance {
    M4SourceProvenance {
        source_m2_schema_version: "ten-minute-m2-dataset.v2".to_string(),
        max_markout_lag_ms: 5_000,
        max_snapshot_age_ms: 2_000,
        max_m0_anchor_delay_ms: 10_000,
        markouts: M4SourceFile {
            original_path: PathBuf::from("markouts.csv"),
            snapshot_path: PathBuf::from("m4_source_snapshot/markouts.csv"),
            sha256: "sha256:markouts".to_string(),
            bytes: 1,
        },
        microstructure: M4SourceFile {
            original_path: PathBuf::from("microstructure.jsonl"),
            snapshot_path: PathBuf::from("m4_source_snapshot/microstructure.jsonl"),
            sha256: "sha256:microstructure".to_string(),
            bytes: 1,
        },
    }
}

fn row(
    event: &str,
    phase: M2Phase,
    target_settlement_ms: i64,
    z: f64,
    momentum: Option<f64>,
    actual_up: bool,
) -> M2DatasetRow {
    let remaining = i64::from(phase.remaining_secs()) * 1_000;
    M2DatasetRow {
        event_cluster_id: event.to_string(),
        phase,
        window_start_ms: target_settlement_ms - 600_000,
        observation_time_ms: target_settlement_ms - remaining,
        observation_id: format!("{event}-{phase:?}"),
        target_settlement_ms,
        strike_price: 100.0,
        current_price: 101.0,
        distance_to_strike_bps: z * 10.0,
        m0_remaining_volatility_bps: 20.0,
        remaining_secs: phase.remaining_secs(),
        z_remaining: z,
        price_change_60s_bps: momentum,
        actual_up,
    }
}
