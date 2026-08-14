use std::{
    fs,
    sync::atomic::{AtomicU64, Ordering},
};

use trading_system::research::ten_minute_path_risk::{
    FrozenPathRiskModel, LinearPathHead, PathQuantileModel, PathRiskFirstSideModel,
    PathRiskModelState, PathRiskPhase, PathRiskPhaseModel, PathRiskTrainingOutput,
    PathRiskTrainingReport, PathTouchCurveModel, load_path_risk_artifact,
    persist_path_risk_artifact_atomic,
};

static NEXT_FIXTURE: AtomicU64 = AtomicU64::new(0);

#[test]
fn artifact_round_trip_preserves_identity_and_rejects_overwrite() {
    let root = std::env::temp_dir().join(format!(
        "ten-minute-path-risk-artifact-{}-{}",
        std::process::id(),
        NEXT_FIXTURE.fetch_add(1, Ordering::Relaxed)
    ));
    fs::create_dir_all(&root).unwrap();
    let path = root.join("path_risk_v1.json");
    let output = training_output();

    persist_path_risk_artifact_atomic(&path, &output).expect("persist artifact");
    let restored = load_path_risk_artifact(&path).expect("load artifact");
    assert_eq!(restored, output);
    assert!(persist_path_risk_artifact_atomic(&path, &output).is_err());

    let _ = fs::remove_dir_all(root);
}

fn training_output() -> PathRiskTrainingOutput {
    PathRiskTrainingOutput {
        artifact_id: "sha256:path-risk-test".into(),
        model: FrozenPathRiskModel {
            schema_version: "ten-minute-path-risk-model.v1".into(),
            model_version: "path-risk-test.v1".into(),
            training_cutoff_ms: 1_800_000_000_000,
            source_identity_sha256: "sha256:source".into(),
            phase_models: vec![phase_model()],
            state: PathRiskModelState::CollectingOos,
            blockers: vec![],
            actionable: false,
        },
        report: PathRiskTrainingReport {
            schema_version: "ten-minute-path-risk-training-report.v1".into(),
            artifact_id: "sha256:path-risk-test".into(),
            source_identity_sha256: "sha256:source".into(),
            training_cutoff_ms: 1_800_000_000_000,
            phase_reports: vec![],
            state: PathRiskModelState::CollectingOos,
            blockers: vec![],
            actionable: false,
        },
    }
}

fn phase_model() -> PathRiskPhaseModel {
    let quantiles = PathQuantileModel {
        p50: head(4.0),
        p80: head(8.0),
        p95: head(12.0),
    };
    PathRiskPhaseModel {
        phase: PathRiskPhase::Seconds120,
        horizon_ms: 480_000,
        feature_names: vec!["feature".into()],
        feature_means: vec![0.0],
        feature_scales: vec![1.0],
        material_move_bps: 4.0,
        upper_excursion: quantiles.clone(),
        lower_excursion: quantiles.clone(),
        upper_time: quantiles.clone(),
        lower_time: quantiles,
        upper_touch: PathTouchCurveModel {
            barriers_bps: vec![4.0],
            logit_heads: vec![head(0.0)],
        },
        lower_touch: PathTouchCurveModel {
            barriers_bps: vec![4.0],
            logit_heads: vec![head(0.0)],
        },
        first_side: PathRiskFirstSideModel {
            upper: head(0.0),
            lower: head(0.0),
            neither: head(0.0),
        },
        actionable: false,
    }
}

fn head(intercept: f64) -> LinearPathHead {
    LinearPathHead {
        intercept,
        coefficients: vec![0.0; 2],
    }
}
