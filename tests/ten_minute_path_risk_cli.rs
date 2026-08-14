use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
    sync::atomic::{AtomicU64, Ordering},
};

use trading_system::research::ten_minute_path_risk::{
    FrozenPathRiskModel, LinearPathHead, PATH_RISK_IDENTITY_FILE, PATH_RISK_OOS_REPORT_FILE,
    PATH_RISK_PREDICTIONS_FILE, PATH_RISK_RUNTIME_STATE_FILE, PATH_RISK_SETTLEMENTS_FILE,
    PathQuantileModel, PathRiskCoverage, PathRiskFirstSideModel, PathRiskModelState, PathRiskPhase,
    PathRiskPhaseModel, PathRiskPhaseTrainingReport, PathRiskTrainingOutput,
    PathRiskTrainingReport, PathTouchCurveModel, persist_path_risk_artifact_atomic,
};

static NEXT_ROOT: AtomicU64 = AtomicU64::new(0);

#[test]
fn standalone_status_is_read_only_and_contains_no_settlement_direction() {
    let root = temp_root();
    fs::create_dir_all(&root).unwrap();
    let artifact = root.join("path_risk_v1.json");
    persist_path_risk_artifact_atomic(&artifact, &training_output()).unwrap();
    let before = fs::read(&artifact).unwrap();

    let output = command()
        .args([
            "ten-minute-path-risk",
            "status",
            "--artifact",
            path(&artifact),
        ])
        .output()
        .expect("run PathRisk status");
    let text = combined(&output);
    assert!(output.status.success(), "{text}");
    assert!(text.contains("PathRisk"), "{text}");
    assert!(text.contains("120秒"), "{text}");
    assert!(text.contains("180秒"), "{text}");
    assert!(text.contains("RESEARCH ONLY"), "{text}");
    assert!(text.contains("NO TRADE"), "{text}");
    assert!(!text.contains("P(UP)"), "{text}");
    assert!(!text.contains("P(DOWN)"), "{text}");
    assert!(!text.contains("多数"), "{text}");
    assert_eq!(before, fs::read(&artifact).unwrap());

    fs::remove_dir_all(root).unwrap();
}

#[test]
fn standalone_oos_init_creates_separate_restart_safe_runtime() {
    let root = temp_root();
    fs::create_dir_all(&root).unwrap();
    let artifact = root.join("path_risk_v1.json");
    let samples = root.join("samples.csv");
    let markouts = root.join("markouts.csv");
    let microstructure = root.join("microstructure.csv");
    let runtime = root.join("runtime");
    persist_path_risk_artifact_atomic(&artifact, &training_output()).unwrap();
    fs::write(
        &samples,
        "schema_version,event_cluster_id,sample_time,window_start_time,target_settlement_time\n",
    )
    .unwrap();
    fs::write(&markouts, "schema_version\n").unwrap();
    fs::write(&microstructure, "schema_version\n").unwrap();

    let init = command()
        .args([
            "ten-minute-path-risk",
            "oos",
            "init",
            "--artifact",
            path(&artifact),
            "--samples",
            path(&samples),
            "--markouts",
            path(&markouts),
            "--microstructure",
            path(&microstructure),
            "--output-dir",
            path(&runtime),
        ])
        .output()
        .expect("initialize PathRisk OOS");
    let init_text = combined(&init);
    assert!(init.status.success(), "{init_text}");
    for name in [
        PATH_RISK_IDENTITY_FILE,
        PATH_RISK_RUNTIME_STATE_FILE,
        PATH_RISK_PREDICTIONS_FILE,
        PATH_RISK_SETTLEMENTS_FILE,
        PATH_RISK_OOS_REPORT_FILE,
    ] {
        assert!(runtime.join(name).is_file(), "missing {name}");
    }

    let status = command()
        .args([
            "ten-minute-path-risk",
            "oos",
            "status",
            "--output-dir",
            path(&runtime),
        ])
        .output()
        .expect("read PathRisk OOS status");
    let text = combined(&status);
    assert!(status.status.success(), "{text}");
    assert!(text.contains("PathRisk OOS"), "{text}");
    assert!(text.contains("120秒"), "{text}");
    assert!(text.contains("180秒"), "{text}");
    assert!(!text.contains("P(UP)"), "{text}");
    assert!(!text.contains("P(DOWN)"), "{text}");

    fs::remove_dir_all(root).unwrap();
}

fn training_output() -> PathRiskTrainingOutput {
    let artifact_id = "sha256:path-risk-cli".to_string();
    let source = "sha256:path-risk-source".to_string();
    let blockers = vec!["future_oos_not_complete".to_string()];
    PathRiskTrainingOutput {
        artifact_id: artifact_id.clone(),
        model: FrozenPathRiskModel {
            schema_version: "ten-minute-path-risk-model.v1".into(),
            model_version: "path-risk-cli.v1".into(),
            training_cutoff_ms: 1_800_000_000_000,
            source_identity_sha256: source.clone(),
            phase_models: vec![
                phase_model(PathRiskPhase::Seconds120, 480_000),
                phase_model(PathRiskPhase::Seconds180, 420_000),
            ],
            state: PathRiskModelState::ResearchRejected,
            blockers: blockers.clone(),
            actionable: false,
        },
        report: PathRiskTrainingReport {
            schema_version: "ten-minute-path-risk-training-report.v1".into(),
            artifact_id,
            source_identity_sha256: source,
            training_cutoff_ms: 1_800_000_000_000,
            phase_reports: vec![
                phase_report(PathRiskPhase::Seconds120),
                phase_report(PathRiskPhase::Seconds180),
            ],
            state: PathRiskModelState::ResearchRejected,
            blockers,
            actionable: false,
        },
    }
}

fn phase_report(phase: PathRiskPhase) -> PathRiskPhaseTrainingReport {
    PathRiskPhaseTrainingReport {
        phase,
        training_windows: 240,
        selection_windows: 80,
        holdout_windows: 70,
        selected_l2: 0.1,
        material_move_bps: 4.2,
        holdout_pinball_loss: 1.2,
        baseline_pinball_loss: 1.1,
        p50_coverage: 0.49,
        p80_coverage: 0.79,
        p95_coverage: 0.94,
        first_side_brier: 0.2,
        first_side_log_loss: 0.8,
        baseline_first_side_log_loss: 0.75,
        coverage: PathRiskCoverage {
            sessions: vec!["asia".into(), "europe".into(), "us".into()],
            volatility_regimes: vec!["low".into(), "high".into()],
        },
        blockers: vec!["pinball_does_not_beat_phase_baseline".into()],
    }
}

fn phase_model(phase: PathRiskPhase, horizon_ms: i64) -> PathRiskPhaseModel {
    let quantiles = PathQuantileModel {
        p50: head(4.0),
        p80: head(8.0),
        p95: head(12.0),
    };
    PathRiskPhaseModel {
        phase,
        horizon_ms,
        feature_names: vec!["feature".into()],
        feature_means: vec![0.0],
        feature_scales: vec![1.0],
        material_move_bps: 4.2,
        upper_excursion: quantiles.clone(),
        lower_excursion: quantiles.clone(),
        upper_time: quantiles.clone(),
        lower_time: quantiles,
        upper_touch: curve(),
        lower_touch: curve(),
        first_side: PathRiskFirstSideModel {
            upper: head(0.0),
            lower: head(0.0),
            neither: head(0.0),
        },
        actionable: false,
    }
}

fn curve() -> PathTouchCurveModel {
    PathTouchCurveModel {
        barriers_bps: vec![4.0, 8.0, 12.0],
        logit_heads: vec![head(1.0), head(0.0), head(-1.0)],
    }
}

fn head(intercept: f64) -> LinearPathHead {
    LinearPathHead {
        intercept,
        coefficients: vec![0.0; 2],
    }
}

fn command() -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_trading_system"));
    command.current_dir(env!("CARGO_MANIFEST_DIR"));
    command
}

fn path(path: &Path) -> &str {
    path.to_str().unwrap()
}

fn combined(output: &std::process::Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    )
}

fn temp_root() -> PathBuf {
    std::env::temp_dir().join(format!(
        "path-risk-cli-{}-{}",
        std::process::id(),
        NEXT_ROOT.fetch_add(1, Ordering::Relaxed)
    ))
}
