use std::{collections::BTreeSet, fs, path::PathBuf};

use trading_system::research::{
    ten_minute_m2::{
        FrozenM2ProbabilityModel, M2Candidate, M2DatasetRow, M2ModelState, M2ModelTrainingSummary,
        M2Phase,
    },
    ten_minute_m4::{
        M3V3BaselineArtifact, M4_CANDIDATE_FILE, M4_RELIABILITY_FILE, M4_TRAINING_REPORT_FILE,
        M4FrozenBaselines, M4ProbabilityMetrics, M4ReleaseRequirements, M4SourceFile,
        M4SourceProvenance, M4TrainingConfig, build_m4_dataset_from_m2_rows, evaluate_m4_holdout,
        m4_preflight_blockers, m4_release_blockers, persist_m4_evaluation,
        persist_m4_preflight_rejection, train_m4_development,
    },
};

#[test]
fn probability_improvement_cannot_hide_worse_calibration() {
    let primary = metrics(0.24, 0.68, 0.05, 0.0, 1.0, 60.0, Some(0.10));
    let mut m4 = metrics(0.22, 0.64, 0.06, 0.0, 1.0, 60.0, Some(0.10));
    let blockers = m4_release_blockers(
        &m4,
        &primary,
        &m4,
        &primary,
        &m4,
        &primary,
        &coverage("asia", "us"),
        &coverage("low", "high"),
        &M4ReleaseRequirements::default(),
    );
    assert_eq!(blockers, vec!["holdout_ece_worse_than_primary"]);

    m4.ece = 0.05;
    assert!(
        m4_release_blockers(
            &m4,
            &primary,
            &m4,
            &primary,
            &m4,
            &primary,
            &coverage("asia", "us"),
            &coverage("low", "high"),
            &M4ReleaseRequirements::default(),
        )
        .is_empty()
    );
}

#[test]
fn every_release_gate_has_a_stable_blocker() {
    let primary = metrics(0.24, 0.68, 0.05, 0.0, 1.0, 60.0, Some(0.10));
    let m4 = metrics(0.25, 0.69, 0.06, 0.2, 0.7, 40.0, Some(0.30));
    let mut m2 = m4.clone();
    let mut m3 = m4.clone();
    let primary_m2 = primary.clone();
    let primary_m3 = primary.clone();
    m2.brier = primary_m2.brier + 0.006;
    m3.brier = primary_m3.brier + 0.006;

    let blockers = m4_release_blockers(
        &m4,
        &primary,
        &m2,
        &primary_m2,
        &m3,
        &primary_m3,
        &coverage("us", "us"),
        &coverage("low", "low"),
        &M4ReleaseRequirements::default(),
    );
    for expected in [
        "holdout_brier_not_better_than_primary",
        "holdout_log_loss_not_better_than_primary",
        "holdout_ece_worse_than_primary",
        "m2_phase_brier_regression_gt_0_005",
        "m3_phase_brier_regression_gt_0_005",
        "calibration_intercept_out_of_range",
        "calibration_slope_out_of_range",
        "high_confidence_events_lt_50",
        "high_confidence_error_rate_gt_0_20",
        "session_coverage_lt_2",
        "volatility_coverage_lt_2",
    ] {
        assert!(
            blockers.iter().any(|value| value == expected),
            "missing {expected}"
        );
    }
}

#[test]
fn completed_evaluation_writes_candidate_only_when_all_gates_pass_and_rejects_collisions() {
    let dataset = synthetic_dataset();
    let training = train_m4_development(
        &dataset,
        &M4TrainingConfig {
            holdout_events: 120,
            initial_training_events: 80,
            fold_events: 40,
            ..M4TrainingConfig::default()
        },
    )
    .unwrap();
    let baselines = bad_baselines();
    let requirements = M4ReleaseRequirements {
        max_phase_brier_regression: 1.0,
        max_abs_calibration_intercept: 100.0,
        min_calibration_slope: -100.0,
        max_calibration_slope: 100.0,
        min_high_confidence_events: 0.0,
        max_high_confidence_error_rate: 1.0,
        min_sessions: 1,
        min_volatility_regimes: 1,
    };
    let output = evaluate_m4_holdout(&dataset, &training, &baselines, &requirements).unwrap();
    assert!(
        output.report.blockers.is_empty(),
        "{:?}",
        output.report.blockers
    );
    assert!(output.candidate.is_some());
    assert!(!output.report.actionable);
    assert!(!output.candidate.as_ref().unwrap().actionable);

    let root = std::env::temp_dir().join(format!(
        "m4-artifact-{}-{}",
        std::process::id(),
        chrono::Utc::now().timestamp_nanos_opt().unwrap_or_default()
    ));
    fs::create_dir_all(&root).unwrap();
    persist_m4_evaluation(&root, &output).unwrap();
    assert!(root.join(M4_TRAINING_REPORT_FILE).is_file());
    assert!(root.join(M4_RELIABILITY_FILE).is_file());
    assert!(root.join(M4_CANDIDATE_FILE).is_file());
    assert!(persist_m4_evaluation(&root, &output).is_err());
    fs::remove_dir_all(root).ok();
}

#[test]
fn ordinary_sample_insufficiency_persists_a_rejected_non_candidate_report() {
    let dataset = synthetic_dataset_with_events(155);
    let config = M4TrainingConfig::default();
    let blockers = m4_preflight_blockers(&dataset, &config).unwrap();
    assert_eq!(
        blockers,
        vec!["insufficient_events_for_development_and_holdout:required=201:actual=155"]
    );
    let root = std::env::temp_dir().join(format!(
        "m4-insufficient-{}-{}",
        std::process::id(),
        chrono::Utc::now().timestamp_nanos_opt().unwrap_or_default()
    ));
    fs::create_dir_all(&root).unwrap();
    persist_m4_preflight_rejection(&root, &dataset, &config, blockers).unwrap();
    assert!(root.join(M4_TRAINING_REPORT_FILE).is_file());
    assert!(!root.join(M4_CANDIDATE_FILE).exists());
    let value: serde_json::Value =
        serde_json::from_slice(&fs::read(root.join(M4_TRAINING_REPORT_FILE)).unwrap()).unwrap();
    assert_eq!(value["candidate_created"], false);
    assert_eq!(value["actionable"], false);
    fs::remove_dir_all(root).ok();
}

fn metrics(
    brier: f64,
    log_loss: f64,
    ece: f64,
    intercept: f64,
    slope: f64,
    high_confidence: f64,
    high_confidence_error: Option<f64>,
) -> M4ProbabilityMetrics {
    M4ProbabilityMetrics {
        row_count: 120,
        independent_events: 120,
        effective_event_weight: 120.0,
        brier,
        log_loss,
        auc: 0.7,
        ece,
        calibration_intercept: intercept,
        calibration_slope: slope,
        high_confidence_event_weight: high_confidence,
        high_confidence_error_rate: high_confidence_error,
    }
}

fn coverage(first: &str, second: &str) -> BTreeSet<String> {
    [first.to_string(), second.to_string()]
        .into_iter()
        .collect()
}

fn synthetic_dataset() -> trading_system::research::ten_minute_m4::M4Dataset {
    synthetic_dataset_with_events(240)
}

fn synthetic_dataset_with_events(
    events: usize,
) -> trading_system::research::ten_minute_m4::M4Dataset {
    let mut rows = Vec::new();
    for index in 0..events {
        let actual_up = index % 2 == 0;
        let sign = if actual_up { 1.0 } else { -1.0 };
        let start = 1_800_000_000_000 + index as i64 * 600_000;
        for phase in [M2Phase::M2, M2Phase::M3] {
            let z = if phase == M2Phase::M2 {
                1.5 * sign
            } else {
                2.0 * sign
            };
            rows.push(M2DatasetRow {
                event_cluster_id: format!("event-{index:03}"),
                phase,
                window_start_ms: start,
                observation_time_ms: start + phase.elapsed_ms(),
                observation_id: format!("event-{index:03}-{phase:?}"),
                target_settlement_ms: start + 600_000,
                strike_price: 100.0,
                current_price: 100.0,
                distance_to_strike_bps: z,
                m0_remaining_volatility_bps: 20.0,
                remaining_secs: phase.remaining_secs(),
                z_remaining: z,
                price_change_60s_bps: Some(0.2 * sign),
                actual_up,
            });
        }
    }
    build_m4_dataset_from_m2_rows(
        &rows,
        M4SourceProvenance {
            source_m2_schema_version: "ten-minute-m2-dataset.v2".to_string(),
            max_markout_lag_ms: 5_000,
            max_snapshot_age_ms: 2_000,
            max_m0_anchor_delay_ms: 10_000,
            markouts: source("markouts.csv"),
            microstructure: source("microstructure.csv"),
        },
    )
    .unwrap()
}

fn source(name: &str) -> M4SourceFile {
    M4SourceFile {
        original_path: PathBuf::from(name),
        snapshot_path: PathBuf::from(format!("m4_source_snapshot/{name}")),
        sha256: format!("sha256:{name}"),
        bytes: 1,
    }
}

fn bad_baselines() -> M4FrozenBaselines {
    let raw_version = "m3_distance_shadow.v2-bad";
    M4FrozenBaselines {
        m2_z: frozen(M2Candidate::M2ZOnly, "m2-z", vec![0.0, -3.0]),
        m2_momentum: frozen(
            M2Candidate::M2ZMomentum,
            "m2-momentum",
            vec![0.0, -2.0, -1.0],
        ),
        m3_raw: frozen(M2Candidate::M3DistanceShadow, raw_version, vec![0.0, -3.0]),
        m3_v3: M3V3BaselineArtifact::new(
            "sha256:source",
            raw_version,
            1_700_000_000_000,
            100,
            0.0,
            1.0,
            1e-6,
        )
        .unwrap(),
    }
}

fn frozen(
    candidate: M2Candidate,
    version: &str,
    coefficients: Vec<f64>,
) -> FrozenM2ProbabilityModel {
    let feature_names = match candidate {
        M2Candidate::M2ZOnly => vec!["z_remaining".to_string()],
        M2Candidate::M2ZMomentum => {
            vec![
                "z_remaining".to_string(),
                "price_change_60s_bps".to_string(),
            ]
        }
        M2Candidate::M3DistanceShadow => vec!["distance_to_strike_bps".to_string()],
    };
    FrozenM2ProbabilityModel {
        schema_version: "ten-minute-m2-probability-model.v2".to_string(),
        model_version: version.to_string(),
        protocol_hash: "same-protocol".to_string(),
        candidate,
        trained_through_ms: 1_700_000_000_000,
        feature_means: vec![0.0; feature_names.len()],
        feature_scales: vec![1.0; feature_names.len()],
        feature_names,
        coefficients,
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
