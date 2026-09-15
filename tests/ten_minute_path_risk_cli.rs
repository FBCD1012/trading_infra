use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
    sync::atomic::{AtomicU64, Ordering},
};

use chrono::{SecondsFormat, TimeZone, Utc};
use trading_research::ten_minute_path_risk::{
    FrozenPathRiskModel, LinearPathHead, PATH_RISK_COVERAGE_SETTLEMENTS_FILE,
    PATH_RISK_IDENTITY_FILE, PATH_RISK_OOS_REPORT_FILE, PATH_RISK_PREDICTIONS_FILE,
    PATH_RISK_RUNTIME_STATE_FILE, PATH_RISK_SETTLEMENTS_FILE,
    PATH_RISK_STRUCTURAL_FROZEN_ARTIFACT_FILE, PathQuantileModel, PathRiskCoverage,
    PathRiskFeatureRecipe, PathRiskFirstSideModel, PathRiskModelState, PathRiskPhase,
    PathRiskPhaseModel, PathRiskPhaseTrainingReport, PathRiskStructuralCandidateOutput,
    PathRiskTrainingOutput, PathRiskTrainingReport, PathRiskVariantKind, PathTouchCurveModel,
    load_path_risk_runtime_identity, persist_path_risk_artifact_atomic,
};

static NEXT_ROOT: AtomicU64 = AtomicU64::new(0);

#[test]
fn raw_only_oos_cli_has_explicit_command_and_isolated_default() {
    let result = command()
        .args(["ten-minute-path-risk", "oos-raw-v2", "init", "--help"])
        .output()
        .unwrap();
    let text = combined(&result);
    assert!(result.status.success(), "{text}");
    assert!(
        text.contains("ten_minute_path_risk_v2_raw_future_oos_v2"),
        "{text}"
    );
    assert!(!text.contains("ten_minute_path_risk_v2_future_oos_v1"));
}

#[test]
fn legacy_v2_cli_cannot_resume_calibrated_collection() {
    let root = temp_root();
    let result = command()
        .args([
            "ten-minute-path-risk",
            "oos-v2",
            "update",
            "--output-dir",
            path(&root),
        ])
        .output()
        .unwrap();
    assert!(!result.status.success());
    assert!(
        combined(&result).contains("read-only"),
        "{}",
        combined(&result)
    );
    assert!(!root.exists());
}

#[test]
fn v2_future_oos_cli_exposes_explicit_research_only_lifecycle() {
    let output = command()
        .args(["ten-minute-path-risk", "oos-v2", "--help"])
        .output()
        .expect("read Path Risk V2 Future OOS help");
    let text = combined(&output);
    assert!(output.status.success(), "{text}");
    assert!(text.contains("init"), "{text}");
    assert!(text.contains("update"), "{text}");
    assert!(text.contains("status"), "{text}");
}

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
        PATH_RISK_COVERAGE_SETTLEMENTS_FILE,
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

#[test]
fn standalone_path_shape_oos_init_freezes_structural_candidate_separately() {
    let root = temp_root();
    fs::create_dir_all(&root).unwrap();
    let candidate = root.join("path_risk_structural_v1.json");
    let samples = root.join("samples.csv");
    let markouts = root.join("markouts.csv");
    let microstructure = root.join("microstructure.csv");
    let runtime = root.join("path-shape-runtime");
    fs::write(
        &candidate,
        serde_json::to_vec_pretty(&structural_shape_candidate()).unwrap(),
    )
    .unwrap();
    for source in [&samples, &markouts, &microstructure] {
        fs::write(source, "schema_version\n").unwrap();
    }

    let init = command()
        .args([
            "ten-minute-path-risk",
            "oos",
            "init-structural",
            "--candidate",
            path(&candidate),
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
        .expect("initialize standalone Path-Shape OOS");
    let text = combined(&init);
    assert!(init.status.success(), "{text}");
    assert!(text.contains("Path-Shape 已初始化"), "{text}");
    assert!(text.contains("RESEARCH ONLY"), "{text}");
    assert!(text.contains("NO TRADE"), "{text}");
    for forbidden in ["P(UP)", "P(DOWN)", "多数", "实际=", "买入", "卖出"] {
        assert!(!text.contains(forbidden), "unexpected {forbidden}: {text}");
    }
    assert!(
        runtime
            .join(PATH_RISK_STRUCTURAL_FROZEN_ARTIFACT_FILE)
            .is_file()
    );
    assert!(runtime.join(PATH_RISK_SETTLEMENTS_FILE).is_file());
    assert!(runtime.join(PATH_RISK_COVERAGE_SETTLEMENTS_FILE).is_file());
    let identity = load_path_risk_runtime_identity(&runtime).unwrap();
    assert_eq!(identity.structural_kind, Some(PathRiskVariantKind::Shape));
    assert!(identity.oos_start_window_ms.unwrap() > identity.created_at_ms);

    fs::remove_dir_all(root).unwrap();
}

#[test]
fn standalone_l2_sweep_writes_compact_direction_neutral_comparison() {
    let root = temp_root();
    fs::create_dir_all(&root).unwrap();
    let (markouts, microstructure) = write_sweep_fixture(&root, 40);
    let output_dir = root.join("sweep");

    let output = command()
        .args([
            "ten-minute-path-risk",
            "l2-sweep",
            "--markouts",
            path(&markouts),
            "--microstructure",
            path(&microstructure),
            "--output-dir",
            path(&output_dir),
            "--min-windows-per-phase",
            "16",
            "--optimization-iterations",
            "20",
            "--l2",
            "0.1",
            "--l2",
            "0.3",
        ])
        .output()
        .expect("run PathRisk L2 sweep");
    let text = combined(&output);
    assert!(output.status.success(), "{text}");
    assert!(text.contains("L2=0.100"), "{text}");
    assert!(text.contains("L2=0.300"), "{text}");
    assert!(text.contains("120秒"), "{text}");
    assert!(text.contains("180秒"), "{text}");
    assert!(text.contains("候选差异"), "{text}");
    assert!(text.contains("RESEARCH ONLY"), "{text}");
    assert!(!text.contains("P(UP)"), "{text}");
    assert!(!text.contains("P(DOWN)"), "{text}");
    assert!(!text.contains("多数"), "{text}");
    assert!(output_dir.join("l2_sweep_report_v1.json").is_file());

    fs::remove_dir_all(root).unwrap();
}

#[test]
fn standalone_structural_sweep_trains_three_compact_pure_path_candidates() {
    let root = temp_root();
    fs::create_dir_all(&root).unwrap();
    let (markouts, microstructure) = write_sweep_fixture(&root, 40);
    let output_dir = root.join("structural");

    let output = command()
        .args([
            "ten-minute-path-risk",
            "structural-sweep",
            "--markouts",
            path(&markouts),
            "--microstructure",
            path(&microstructure),
            "--output-dir",
            path(&output_dir),
            "--min-training-windows",
            "16",
            "--optimization-iterations",
            "20",
        ])
        .output()
        .expect("run PathRisk structural sweep");
    let text = combined(&output);
    assert!(output.status.success(), "{text}");
    assert!(text.contains("Path-Stable"), "{text}");
    assert!(text.contains("Path-Shape"), "{text}");
    assert!(text.contains("Path-Pooled"), "{text}");
    assert!(text.contains("纯路径"), "{text}");
    assert!(text.contains("120秒"), "{text}");
    assert!(text.contains("180秒"), "{text}");
    assert!(text.contains("RESEARCH ONLY"), "{text}");
    assert!(!text.contains("首次路径LogLoss"), "{text}");
    assert!(!text.contains("P(UP)"), "{text}");
    assert!(!text.contains("P(DOWN)"), "{text}");
    assert!(!text.contains("多数"), "{text}");
    assert!(
        output_dir.join("structural_sweep_report_v1.json").is_file(),
        "{text}"
    );

    fs::remove_dir_all(root).unwrap();
}

#[test]
fn standalone_shape_calibration_reports_compact_direction_neutral_metrics() {
    let root = temp_root();
    fs::create_dir_all(&root).unwrap();
    let (markouts, microstructure) = write_sweep_fixture(&root, 50);
    let output_dir = root.join("shape-calibration");

    let output = command()
        .args([
            "ten-minute-path-risk",
            "calibrate-shape",
            "--markouts",
            path(&markouts),
            "--microstructure",
            path(&microstructure),
            "--output-dir",
            path(&output_dir),
            "--min-training-windows",
            "24",
            "--min-calibration-windows",
            "4",
            "--optimization-iterations",
            "20",
        ])
        .output()
        .expect("run Path-Shape calibration");
    let text = combined(&output);
    assert!(output.status.success(), "{text}");
    assert!(text.contains("Path-Shape 校准"), "{text}");
    assert!(text.contains("原始="), "{text}");
    assert!(text.contains("校准="), "{text}");
    assert!(text.contains("120秒"), "{text}");
    assert!(text.contains("180秒"), "{text}");
    assert!(text.contains("覆盖="), "{text}");
    assert!(text.contains("RESEARCH ONLY"), "{text}");
    assert!(text.contains("NO TRADE"), "{text}");
    for forbidden in ["P(UP)", "P(DOWN)", "多数", "实际=", "买入", "卖出"] {
        assert!(!text.contains(forbidden), "unexpected {forbidden}: {text}");
    }
    assert!(output_dir.join("path_shape_calibrated_v1.json").is_file());
    assert!(output_dir.join("dataset_manifest_v1.json").is_file());
    assert!(output_dir.join("calibration_report_v1.json").is_file());

    fs::remove_dir_all(root).unwrap();
}

fn write_sweep_fixture(root: &Path, windows: usize) -> (PathBuf, PathBuf) {
    let markouts = root.join("sweep_markouts.csv");
    let microstructure = root.join("sweep_microstructure.csv");
    let mut markout_rows = vec!["schema_version,event_cluster_id,sample_time,target_markout_time,actual_markout_time,settlement_price_source,lag_ms,timely,settlement_price,context_json".to_string()];
    let mut microstructure_rows = vec!["schema_version,observation_id,sample_time,sample_type,price,price_source,data_confidence,execution_grade,price_change_10s_bps,price_change_30s_bps,price_change_60s_bps,price_change_180s_bps,cvd_delta_10s,cvd_delta_60s,flow_decay_score,max_latency_ms,orderbook_age_ms".to_string()];
    let first = 1_800_500_000_000_i64;
    for index in 0..windows {
        let start = first + index as i64 * 600_000;
        let target = start + 600_000;
        let context = serde_json::json!({
            "schema_version": "ten_minute_pricing_context.v1",
            "base": {"window_start_ms": start, "target_settlement_ms": target, "strike_price": 100.0}
        });
        markout_rows.push(format!(
            "ten_minute_pricing_markout.v4,window-{index:03},{},{},{},AggTradeLast,100,true,100.01,{}",
            iso(start + 100), iso(target), iso(target + 100), csv_quote(&context.to_string())
        ));
        for elapsed in (120..=600).step_by(10) {
            let feature = index as f64 / windows as f64 * 2.0 - 1.0;
            let price = 100.0 + feature * elapsed as f64 / 60_000.0;
            microstructure_rows.push(format!(
                "microstructure.v3,w{index:03}-{elapsed},{},periodic,{price:.8},AggTradeLast,High,true,{feature:.6},{:.6},{:.6},{:.6},{:.6},{:.6},0.5,100,90",
                iso(start + elapsed * 1_000), feature * 2.0, feature * 3.0, feature * 4.0, feature * 5.0, feature * 6.0
            ));
        }
    }
    fs::write(&markouts, markout_rows.join("\n") + "\n").unwrap();
    fs::write(&microstructure, microstructure_rows.join("\n") + "\n").unwrap();
    (markouts, microstructure)
}

fn iso(timestamp_ms: i64) -> String {
    Utc.timestamp_millis_opt(timestamp_ms)
        .single()
        .unwrap()
        .to_rfc3339_opts(SecondsFormat::Millis, true)
}

fn csv_quote(value: &str) -> String {
    format!("\"{}\"", value.replace('"', "\"\""))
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

fn structural_shape_candidate() -> PathRiskStructuralCandidateOutput {
    let recipe = PathRiskFeatureRecipe::for_kind(PathRiskVariantKind::Shape);
    let mut model = training_output().model;
    model.model_version = "path-risk-shape-cli.v1".into();
    model.state = PathRiskModelState::CollectingOos;
    model.blockers.clear();
    for phase in &mut model.phase_models {
        let count = recipe.transformed_feature_names.len();
        phase.feature_names = recipe.transformed_feature_names.clone();
        phase.feature_means = vec![0.0; count];
        phase.feature_scales = vec![1.0; count];
        for head in [
            &mut phase.upper_excursion.p50,
            &mut phase.upper_excursion.p80,
            &mut phase.upper_excursion.p95,
            &mut phase.lower_excursion.p50,
            &mut phase.lower_excursion.p80,
            &mut phase.lower_excursion.p95,
            &mut phase.upper_time.p50,
            &mut phase.upper_time.p80,
            &mut phase.upper_time.p95,
            &mut phase.lower_time.p50,
            &mut phase.lower_time.p80,
            &mut phase.lower_time.p95,
            &mut phase.first_side.upper,
            &mut phase.first_side.lower,
            &mut phase.first_side.neither,
        ] {
            head.coefficients.resize(count * 2, 0.0);
        }
        for head in phase
            .upper_touch
            .logit_heads
            .iter_mut()
            .chain(&mut phase.lower_touch.logit_heads)
        {
            head.coefficients.resize(count * 2, 0.0);
        }
    }
    PathRiskStructuralCandidateOutput {
        candidate_id: "sha256:path-shape-cli".into(),
        kind: PathRiskVariantKind::Shape,
        recipe,
        l2: 0.1,
        source_identity_sha256: model.source_identity_sha256.clone(),
        training_cutoff_ms: model.training_cutoff_ms,
        model,
        fold_reports: Vec::new(),
        blockers: Vec::new(),
        actionable: false,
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
    let mut command = Command::new(env!("CARGO_BIN_EXE_trading_research"));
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
