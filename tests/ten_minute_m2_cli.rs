use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
    process::Command,
    sync::atomic::{AtomicU64, Ordering},
};

use trading_research::ten_minute_m2::{
    M2Candidate, M2DatasetRow, M2FutureConfig, M2FutureEvent, M2FutureState, M2Phase,
    M3_V3_1_CANDIDATE_FILE, M3_V3_1_TRAINING_REPORT_FILE, M3_V3_CANDIDATE_FILE,
    M3V3CalibrationParameters, M3V3FutureRequirements, build_m2_future_identity, freeze_m2_model,
    freeze_m3_v3_calibration_artifact, initialize_m2_future_oos, initialize_m3_v3_future_oos,
    load_m2_model, persist_m2_model_atomic, update_m3_v3_future_oos,
};

static NEXT_ROOT: AtomicU64 = AtomicU64::new(0);

#[test]
fn rebuild_probability_cli_exposes_only_isolated_research_inputs() {
    let output = Command::new(env!("CARGO_BIN_EXE_trading_research"))
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .args(["ten-minute-m2", "rebuild-probability", "--help"])
        .output()
        .expect("show probability rebuild help");
    let text = combined(&output);
    assert!(output.status.success(), "{text}");
    for expected in [
        "--dataset",
        "--current-models-dir",
        "--transfer-ledger",
        "--output-dir",
    ] {
        assert!(text.contains(expected), "missing {expected}: {text}");
    }
    assert!(!text.contains("--actionable"), "{text}");
}

#[test]
fn pretrain_reconstructed_cli_is_isolated_non_actionable_and_refuses_overwrite() {
    let root = temp_root();
    let dataset = root.join("reconstructed_dataset.json");
    let output_dir = root.join("historical-pretrain");
    fs::create_dir(&root).expect("create fixture root");
    write_reconstructed_dataset(&dataset, 2_100);

    let result = command()
        .args([
            "ten-minute-m2",
            "pretrain-reconstructed",
            "--dataset",
            path(&dataset),
            "--output-dir",
            path(&output_dir),
            "--seed",
            "991",
        ])
        .output()
        .expect("run reconstructed pretraining");
    let text = combined(&result);
    assert!(result.status.success(), "{text}");
    for expected in [
        "历史重建预训练",
        "研究专用 · 不可执行",
        "Future OOS=未读取",
        "m2_z_only.v2",
        "m2_z_momentum.v2",
        "m3_distance_shadow.v2",
    ] {
        assert!(text.contains(expected), "missing {expected}: {text}");
    }
    for file in [
        "m2_z_only.v2.json",
        "m2_z_momentum.v2.json",
        "m3_distance_shadow.v2.json",
        "training_report.json",
        "pretraining_manifest.json",
    ] {
        assert!(output_dir.join(file).is_file(), "missing {file}");
    }

    let repeated = command()
        .args([
            "ten-minute-m2",
            "pretrain-reconstructed",
            "--dataset",
            path(&dataset),
            "--output-dir",
            path(&output_dir),
        ])
        .output()
        .expect("repeat reconstructed pretraining");
    assert!(!repeated.status.success());
    assert!(combined(&repeated).contains("output already exists"));
    fs::remove_dir_all(root).expect("remove fixture");
}

#[test]
fn ten_minute_m2_oos_init_and_read_only_status_are_explicitly_non_actionable() {
    let root = temp_root();
    let models_dir = root.join("models");
    let output_dir = root.join("oos");
    fs::create_dir_all(&models_dir).expect("create models");
    let markouts = root.join("markouts.csv");
    let microstructure = root.join("microstructure.csv");
    fs::write(&markouts, "placeholder\n").expect("write markouts");
    fs::write(&microstructure, "placeholder\n").expect("write microstructure");
    write_models(&models_dir);

    let init = command()
        .args([
            "ten-minute-m2",
            "oos",
            "init",
            "--markouts",
            path(&markouts),
            "--microstructure",
            path(&microstructure),
            "--models-dir",
            path(&models_dir),
            "--output-dir",
            path(&output_dir),
        ])
        .output()
        .expect("run init");
    let init_text = combined(&init);
    assert!(init.status.success(), "{init_text}");
    assert!(init_text.contains("研究验证·不可执行"), "{init_text}");
    assert!(init_text.contains("冻结截止=500000"), "{init_text}");

    let state_path = output_dir.join("m2_future_oos_state_v2.json");
    let before = fs::read(&state_path).expect("read state before status");
    let status = command()
        .args([
            "ten-minute-m2",
            "oos",
            "status",
            "--output-dir",
            path(&output_dir),
        ])
        .output()
        .expect("run status");
    let status_text = combined(&status);
    assert!(status.status.success(), "{status_text}");
    assert!(status_text.contains("正式未来OOS=0"), "{status_text}");
    for candidate in ["m2_z_only.v2", "m2_z_momentum.v2", "m3_distance_shadow.v2"] {
        assert!(status_text.contains(candidate), "{status_text}");
    }
    assert!(
        status_text.contains("阻断=future_events<1000"),
        "{status_text}"
    );
    assert_eq!(
        before,
        fs::read(state_path).expect("read state after status")
    );
    fs::remove_dir_all(root).expect("remove fixture");
}

#[test]
fn ten_minute_m2_oos_init_accepts_an_explicit_best_candidate_subset() {
    let root = temp_root();
    let models_dir = root.join("models");
    let output_dir = root.join("oos");
    fs::create_dir_all(&models_dir).expect("create models");
    let markouts = root.join("markouts.csv");
    let microstructure = root.join("microstructure.csv");
    fs::write(&markouts, "placeholder\n").expect("write markouts");
    fs::write(&microstructure, "placeholder\n").expect("write microstructure");
    write_models(&models_dir);
    fs::remove_file(models_dir.join("m2_z_momentum.v2.json")).expect("remove unselected model");

    let init = command()
        .args([
            "ten-minute-m2",
            "oos",
            "init",
            "--markouts",
            path(&markouts),
            "--microstructure",
            path(&microstructure),
            "--models-dir",
            path(&models_dir),
            "--candidate",
            "m2_z_only.v2",
            "--candidate",
            "m3_distance_shadow.v2",
            "--output-dir",
            path(&output_dir),
        ])
        .output()
        .expect("run selected-candidate init");
    let text = combined(&init);
    assert!(init.status.success(), "{text}");
    let state: M2FutureState = serde_json::from_slice(
        &fs::read(output_dir.join("m2_future_oos_state_v2.json")).expect("read state"),
    )
    .expect("parse state");
    assert_eq!(state.identity.models.len(), 2);
    assert!(
        state
            .identity
            .models
            .iter()
            .all(|model| model.candidate != M2Candidate::M2ZMomentum)
    );
    fs::remove_dir_all(root).expect("remove fixture");
}

#[test]
fn m3_v3_status_prints_paired_metrics_cutoff_and_blockers() {
    let root = temp_root();
    let models_dir = root.join("models");
    let source_dir = root.join("source-v2");
    let candidate_dir = root.join("candidate-v3");
    let output_dir = root.join("future-v3");
    fs::create_dir_all(&models_dir).unwrap();
    write_models(&models_dir);
    let models = M2Candidate::ALL
        .into_iter()
        .map(|candidate| load_m2_model(&models_dir.join(format!("{}.json", candidate.name()))))
        .collect::<anyhow::Result<Vec<_>>>()
        .unwrap();
    let identity = build_m2_future_identity(
        root.join("markouts.csv"),
        root.join("microstructure.csv"),
        &models,
        &M2FutureConfig::default(),
    )
    .unwrap();
    initialize_m2_future_oos(&source_dir, &identity, &models).unwrap();
    let m3_model_version = identity
        .models
        .iter()
        .find(|model| model.candidate == M2Candidate::M3DistanceShadow)
        .unwrap()
        .model_version
        .clone();
    let artifact = freeze_m3_v3_calibration_artifact(
        &identity.identity_sha256,
        &m3_model_version,
        500_000,
        120,
        M3V3CalibrationParameters {
            intercept: -0.1,
            slope: 1.2,
            input_clip: 1e-6,
        },
    )
    .unwrap();
    fs::create_dir_all(&candidate_dir).unwrap();
    fs::write(
        candidate_dir.join(M3_V3_CANDIDATE_FILE),
        serde_json::to_vec_pretty(&artifact).unwrap(),
    )
    .unwrap();
    initialize_m3_v3_future_oos(
        &candidate_dir,
        &source_dir,
        &output_dir,
        &M3V3FutureRequirements::default(),
    )
    .unwrap();
    let source_state = M2FutureState {
        schema_version: identity.schema_version.clone(),
        identity,
        events: vec![
            M2FutureEvent {
                candidate: M2Candidate::M3DistanceShadow,
                model_version: m3_model_version.clone(),
                event_cluster_id: "future-up".to_string(),
                observation_time_ms: 600_000,
                target_settlement_ms: 1_080_000,
                up_probability: 0.7,
                actual_up: true,
                session: "asia".to_string(),
                volatility_regime: "low".to_string(),
                actionable: false,
            },
            M2FutureEvent {
                candidate: M2Candidate::M3DistanceShadow,
                model_version: m3_model_version,
                event_cluster_id: "future-down".to_string(),
                observation_time_ms: 1_200_000,
                target_settlement_ms: 1_680_000,
                up_probability: 0.3,
                actual_up: false,
                session: "us".to_string(),
                volatility_regime: "medium".to_string(),
                actionable: false,
            },
        ],
        last_dataset_rejections: BTreeMap::new(),
        actionable: false,
    };
    fs::write(
        source_dir.join("m2_future_oos_state_v2.json"),
        serde_json::to_vec_pretty(&source_state).unwrap(),
    )
    .unwrap();
    update_m3_v3_future_oos(&output_dir).unwrap();

    let status = command()
        .args([
            "ten-minute-m2",
            "calibrate-v3",
            "status",
            "--output-dir",
            path(&output_dir),
        ])
        .output()
        .expect("run M3 v3 status");
    let text = combined(&status);
    assert!(status.status.success(), "{text}");
    for expected in [
        "研究专用 · 不可执行",
        "冻结开发截止=500000",
        "正式未来OOS=2",
        "原始M3-v2",
        "校准M3-v3",
        "阻断=future_events<1000",
    ] {
        assert!(text.contains(expected), "missing {expected}: {text}");
    }
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn m3_v3_1_fit_cli_prints_nested_probability_quality_and_stays_isolated() {
    let root = temp_root();
    let models_dir = root.join("models");
    let source_dir = root.join("source-v2");
    let output_dir = root.join("candidate-v3-1");
    fs::create_dir_all(&models_dir).unwrap();
    write_models(&models_dir);
    let models = M2Candidate::ALL
        .into_iter()
        .map(|candidate| load_m2_model(&models_dir.join(format!("{}.json", candidate.name()))))
        .collect::<anyhow::Result<Vec<_>>>()
        .unwrap();
    let identity = build_m2_future_identity(
        root.join("markouts.csv"),
        root.join("microstructure.csv"),
        &models,
        &M2FutureConfig::default(),
    )
    .unwrap();
    initialize_m2_future_oos(&source_dir, &identity, &models).unwrap();
    let model_version = identity
        .models
        .iter()
        .find(|model| model.candidate == M2Candidate::M3DistanceShadow)
        .unwrap()
        .model_version
        .clone();
    let probabilities = [0.1_f64, 0.3, 0.5, 0.7, 0.9];
    let events = (0..600)
        .map(|index| {
            let probability = probabilities[index % probabilities.len()];
            let target = beta_target(probability, -0.35, 1.55, 0.65);
            M2FutureEvent {
                candidate: M2Candidate::M3DistanceShadow,
                model_version: model_version.clone(),
                event_cluster_id: format!("m3-v31-{index:04}"),
                observation_time_ms: 1_000_000 + index as i64 * 600_000,
                target_settlement_ms: 1_480_000 + index as i64 * 600_000,
                up_probability: probability,
                actual_up: (index / probabilities.len() * 37 + index % probabilities.len() * 11)
                    % 100
                    < (target * 100.0).round() as usize,
                session: "us".to_string(),
                volatility_regime: "low".to_string(),
                actionable: false,
            }
        })
        .collect::<Vec<_>>();
    let cutoff = events.last().unwrap().target_settlement_ms;
    fs::write(
        source_dir.join("m2_future_oos_state_v2.json"),
        serde_json::to_vec_pretty(&M2FutureState {
            schema_version: identity.schema_version.clone(),
            identity,
            events,
            last_dataset_rejections: BTreeMap::new(),
            actionable: false,
        })
        .unwrap(),
    )
    .unwrap();

    let result = command()
        .args([
            "ten-minute-m2",
            "calibrate-v3",
            "fit-v3-1",
            "--source-v2-dir",
            path(&source_dir),
            "--output-dir",
            path(&output_dir),
            "--cutoff-ms",
            &cutoff.to_string(),
        ])
        .output()
        .unwrap();
    let text = combined(&result);
    assert!(result.status.success(), "{text}");
    for expected in [
        "嵌套时间OOF",
        "研究专用 · 不可执行",
        "原始M3-v2 Brier=",
        "嵌套挑战者 Brier=",
        "ECE=",
        "最终方法=",
        "候选=已接受",
    ] {
        assert!(text.contains(expected), "missing {expected}: {text}");
    }
    assert!(output_dir.join(M3_V3_1_TRAINING_REPORT_FILE).is_file());
    assert!(output_dir.join(M3_V3_1_CANDIDATE_FILE).is_file());
    assert!(!output_dir.join(M3_V3_CANDIDATE_FILE).exists());
    fs::remove_dir_all(root).unwrap();
}

fn beta_target(probability: f64, intercept: f64, alpha: f64, beta: f64) -> f64 {
    let logit = intercept + alpha * probability.ln() - beta * (1.0 - probability).ln();
    1.0 / (1.0 + (-logit).exp())
}

fn write_reconstructed_dataset(path: &Path, events: usize) {
    let values = (0..events)
        .map(|index| {
            let window = 1_000_000_000_i64 + index as i64 * 600_000;
            let actual_up = index % 2 == 0 || index % 7 == 0;
            let direction = if actual_up { 1.0 } else { -1.0 };
            let distance_m2 = direction * (1.0 + (index % 5) as f64);
            let distance_m3 = direction * (1.5 + (index % 7) as f64);
            serde_json::json!({
                "event_cluster_id": format!("reconstructed-cli-{index}"),
                "window_start_ms": window,
                "target_settlement_ms": window + 600_000,
                "strike_price": 60_000.0,
                "actual_up": actual_up,
                "m0_remaining_volatility_bps": 12.0 + (index % 30) as f64,
                "source_quality": "reconstructed",
                "phases": {
                    "m2": replay_phase("m2", window, 120_000, 480, distance_m2, direction),
                    "m3": replay_phase("m3", window, 180_000, 420, distance_m3, direction)
                }
            })
        })
        .collect::<Vec<_>>();
    fs::write(
        path,
        serde_json::to_vec_pretty(&serde_json::json!({
            "schema_version": "ten_minute_binance_vision_replay.v1",
            "source_quality": "reconstructed",
            "events": values
        }))
        .expect("serialize replay"),
    )
    .expect("write replay");
}

fn replay_phase(
    name: &str,
    window: i64,
    elapsed_ms: i64,
    remaining_secs: u32,
    distance: f64,
    direction: f64,
) -> serde_json::Value {
    serde_json::json!({
        "phase": name,
        "scheduled_observation_ms": window + elapsed_ms,
        "observation_time_ms": window + elapsed_ms - 100,
        "snapshot_age_ms": 100,
        "current_price": 60_000.0 * (1.0 + distance / 10_000.0),
        "distance_to_strike_bps": distance,
        "remaining_secs": remaining_secs,
        "z_remaining": distance / 12.0,
        "price_change_60s_bps": direction * 2.0
    })
}

fn write_models(models_dir: &Path) {
    for (candidate, coefficients) in [
        (M2Candidate::M2ZOnly, vec![0.0, 1.0]),
        (M2Candidate::M2ZMomentum, vec![0.0, 1.0, 0.0]),
        (M2Candidate::M3DistanceShadow, vec![0.0, 1.0]),
    ] {
        let phase = candidate.phase();
        let model = freeze_m2_model(
            candidate,
            "corrected-protocol-v2",
            500_000,
            &[
                row("train-a", 1_000, 480_000, phase, -1.0),
                row("train-b", 2_000, 500_000, phase, 1.0),
            ],
            coefficients,
            0.03,
        )
        .expect("freeze model");
        persist_m2_model_atomic(
            &models_dir.join(format!("{}.json", candidate.name())),
            &model,
        )
        .expect("persist model");
    }
}

fn row(
    event: &str,
    observation_time_ms: i64,
    target_settlement_ms: i64,
    phase: M2Phase,
    z_remaining: f64,
) -> M2DatasetRow {
    M2DatasetRow {
        event_cluster_id: event.to_string(),
        phase,
        window_start_ms: 0,
        observation_time_ms,
        observation_id: format!("observation-{event}"),
        target_settlement_ms,
        strike_price: 100.0,
        current_price: 100.0,
        distance_to_strike_bps: z_remaining * 10.0,
        m0_remaining_volatility_bps: 10.0,
        remaining_secs: if phase == M2Phase::M2 { 480 } else { 420 },
        z_remaining,
        price_change_60s_bps: Some(z_remaining),
        actual_up: z_remaining >= 0.0,
    }
}

fn command() -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_trading_research"));
    command.current_dir(env!("CARGO_MANIFEST_DIR"));
    command
}

fn path(path: &Path) -> &str {
    path.to_str().expect("UTF-8 fixture path")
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
        "m2-oos-cli-{}-{}",
        std::process::id(),
        NEXT_ROOT.fetch_add(1, Ordering::Relaxed)
    ))
}
