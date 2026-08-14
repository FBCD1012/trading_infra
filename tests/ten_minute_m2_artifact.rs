use std::{
    fs,
    path::PathBuf,
    sync::atomic::{AtomicU64, Ordering},
};

use trading_system::research::ten_minute_m2::{
    FrozenM2ProbabilityModel, M2Candidate, M2Dataset, M2DatasetManifest, M2ModelState,
    M2ModelTrainingSummary, M2SourceProvenance, load_m2_dataset, load_m2_model,
    persist_m2_dataset_atomic, persist_m2_model_atomic,
};

static NEXT: AtomicU64 = AtomicU64::new(0);

#[test]
fn dataset_and_model_round_trip_with_trailing_newline() {
    let root = temp_root();
    let dataset_path = root.join("dataset.json");
    let model_path = root.join("model.json");
    let dataset = empty_dataset();
    let model = model(M2ModelState::CollectingOos, "candidate-a");

    persist_m2_dataset_atomic(&dataset_path, &dataset).unwrap();
    persist_m2_model_atomic(&model_path, &model).unwrap();

    assert_eq!(load_m2_dataset(&dataset_path).unwrap(), dataset);
    assert_eq!(load_m2_model(&model_path).unwrap(), model);
    assert!(fs::read_to_string(&model_path).unwrap().ends_with("}\n"));
    assert!(!fs::read_dir(&root).unwrap().any(|entry| {
        entry
            .unwrap()
            .file_name()
            .to_string_lossy()
            .contains(".tmp.")
    }));
    fs::remove_dir_all(root).ok();
}

#[test]
fn incompatible_protocol_is_rejected_and_validated_artifact_is_not_overwritten() {
    let root = temp_root();
    let path = root.join("model.json");
    let accepted = model(M2ModelState::ValidatedResearch, "accepted");
    persist_m2_model_atomic(&path, &accepted).unwrap();

    let replacement = model(M2ModelState::CollectingOos, "replacement");
    assert!(persist_m2_model_atomic(&path, &replacement).is_err());
    assert_eq!(load_m2_model(&path).unwrap().model_version, "accepted");

    let mut invalid = accepted;
    invalid.schema_version = "unsupported".to_string();
    fs::write(&path, serde_json::to_vec(&invalid).unwrap()).unwrap();
    assert!(load_m2_model(&path).is_err());
    fs::remove_dir_all(root).ok();
}

fn empty_dataset() -> M2Dataset {
    let source = M2SourceProvenance {
        path: PathBuf::from("input.csv"),
        sha256: "abc".into(),
        rows: 0,
        first_time_ms: None,
        last_time_ms: None,
    };
    M2Dataset {
        manifest: M2DatasetManifest {
            schema_version: "ten-minute-m2-dataset.v2".into(),
            cohort: "discovery_replay".into(),
            max_markout_lag_ms: 5_000,
            max_snapshot_age_ms: 2_000,
            max_m0_anchor_delay_ms: 10_000,
            input_markout_rows: 0,
            input_microstructure_rows: 0,
            independent_events: 0,
            scored_events: 0,
            duplicate_markout_rows: 0,
            dataset_cutoff_ms: None,
            rejection_counts: Default::default(),
            markout_source: source.clone(),
            microstructure_source: source,
        },
        rows: vec![],
    }
}

fn model(state: M2ModelState, version: &str) -> FrozenM2ProbabilityModel {
    FrozenM2ProbabilityModel {
        schema_version: "ten-minute-m2-probability-model.v2".into(),
        model_version: version.into(),
        protocol_hash: "protocol".into(),
        candidate: M2Candidate::M2ZOnly,
        trained_through_ms: 1,
        feature_names: vec!["z_remaining".into()],
        feature_means: vec![0.0],
        feature_scales: vec![1.0],
        coefficients: vec![0.0, 1.0],
        l2_penalty: 0.01,
        training_summary: M2ModelTrainingSummary {
            independent_events: 1,
            rows: 1,
            up_events: 1,
            up_rate: 1.0,
        },
        state,
        blockers: vec![],
        actionable: false,
    }
}

fn temp_root() -> PathBuf {
    std::env::temp_dir().join(format!(
        "m2-artifact-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ))
}
