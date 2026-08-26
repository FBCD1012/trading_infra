use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
    sync::atomic::{AtomicU64, Ordering},
    time::{SystemTime, UNIX_EPOCH},
};

use chrono::{Duration, SecondsFormat, TimeZone, Utc};
use trading_system::crowd_entry::{
    joint_path::{
        JOINT_FRAME_SCHEMA_VERSION, JOINT_PATH_PROTOCOL_VERSION, JointPathBlockV1,
        JointPathFeatureSpecV1, JointPathStepV1,
    },
    joint_path_model::{
        CrowdEntryJointPathArtifactV1, JOINT_PATH_ARTIFACT_VERSION, JointPathCalibrationStateV1,
        JointPathCalibrationV1, JointPathValidationMetricsV1,
    },
};

static FIXTURE_COUNTER: AtomicU64 = AtomicU64::new(0);

struct FixtureDir {
    path: PathBuf,
}

impl FixtureDir {
    fn new() -> Self {
        let unique = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let path = std::env::temp_dir().join(format!(
            "crowd-entry-joint-path-cli-{}-{unique}-{}",
            std::process::id(),
            FIXTURE_COUNTER.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(&path).unwrap();
        Self { path }
    }

    fn path(&self, name: &str) -> PathBuf {
        self.path.join(name)
    }
}

impl Drop for FixtureDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

#[test]
fn build_rejects_missing_inputs_without_creating_partial_outputs() {
    let fixture = FixtureDir::new();
    let candidate = fixture.path("candidate.json");
    let promoted = fixture.path("promoted.json");
    let report = fixture.path("report.json");

    let output = joint_path_command()
        .args([
            "crowd-entry-joint-path",
            "build",
            "--states",
            path(&fixture.path("missing-states.csv")),
            "--markouts",
            path(&fixture.path("missing-markouts.csv")),
            "--v5-samples",
            path(&fixture.path("missing-v5.csv")),
            "--candidate-artifact",
            path(&candidate),
            "--promoted-artifact",
            path(&promoted),
            "--report",
            path(&report),
        ])
        .output()
        .unwrap();

    assert!(!output.status.success());
    assert!(!candidate.exists());
    assert!(!promoted.exists());
    assert!(!report.exists());
}

#[test]
fn build_rejects_identical_candidate_and_promoted_paths_before_writing() {
    let fixture = FixtureDir::new();
    let states = fixture.path("states.csv");
    let markouts = fixture.path("markouts.csv");
    let v5 = fixture.path("v5.csv");
    fs::write(&states, "header\n").unwrap();
    fs::write(&markouts, "header\n").unwrap();
    fs::write(&v5, "header\n").unwrap();
    let shared = fixture.path("shared.json");
    let report = fixture.path("report.json");

    let output = joint_path_command()
        .args([
            "crowd-entry-joint-path",
            "build",
            "--states",
            path(&states),
            "--markouts",
            path(&markouts),
            "--v5-samples",
            path(&v5),
            "--candidate-artifact",
            path(&shared),
            "--promoted-artifact",
            path(&shared),
            "--report",
            path(&report),
        ])
        .output()
        .unwrap();

    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("same location"), "{stderr}");
    assert!(!shared.exists());
    assert!(!report.exists());
}

#[test]
fn build_names_missing_depth_behavior_when_old_state_rows_are_ineligible() {
    let fixture = FixtureDir::new();
    let states = fixture.path("states.csv");
    let markouts = fixture.path("markouts.csv");
    let v5 = fixture.path("v5.csv");
    fs::write(
        &states,
        "run_id,observation_id,event_cluster_id,sample_time,sample_type,price,data_confidence,execution_grade,cvd_trend,cvd_delta_60s,flow_state,flow_decay_score,price_change_10s_bps,price_change_30s_bps,price_change_60s_bps,depth_pressure,orderbook_age_ms,missing_feeds\nrun,obs,cluster,2026-08-01T00:00:00.000Z,periodic,100,High,true,Up,1,AbsorbedFlow,0.4,0.5,1,1.5,BuyStrengthening,50,\n",
    )
    .unwrap();
    fs::write(
        &markouts,
        "observation_id,target_markout_time,horizon_sec,future_price,raw_markout_bps,volatility_60s_bps,markout_lag_ms,sample_type\nobs,2026-08-01T00:10:00.000Z,600,101,100,2.5,50,periodic\n",
    )
    .unwrap();
    fs::write(
        &v5,
        "signal_ts_ms,target_ts_ms,timely,raw_p_up,final_p_up,event_up\n",
    )
    .unwrap();

    let output = joint_path_command()
        .args([
            "crowd-entry-joint-path",
            "build",
            "--states",
            path(&states),
            "--markouts",
            path(&markouts),
            "--v5-samples",
            path(&v5),
            "--candidate-artifact",
            path(&fixture.path("candidate.json")),
            "--promoted-artifact",
            path(&fixture.path("promoted.json")),
            "--report",
            path(&fixture.path("report.json")),
        ])
        .output()
        .unwrap();

    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("missing_depth_behavior_rows=1"), "{stderr}");
}

#[test]
fn rejected_build_saves_candidate_and_report_without_overwriting_promoted_artifact() {
    let fixture = FixtureDir::new();
    let (states, markouts, v5) = write_training_fixture(&fixture);
    let candidate = fixture.path("candidate.json");
    let promoted = fixture.path("promoted.json");
    let report = fixture.path("report.json");
    fs::write(&promoted, b"PROMOTED-SENTINEL").unwrap();

    let output = joint_path_command()
        .args([
            "crowd-entry-joint-path",
            "build",
            "--states",
            path(&states),
            "--markouts",
            path(&markouts),
            "--v5-samples",
            path(&v5),
            "--candidate-artifact",
            path(&candidate),
            "--promoted-artifact",
            path(&promoted),
            "--report",
            path(&report),
            "--paths",
            "1",
        ])
        .output()
        .unwrap();

    let combined = format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(output.status.success(), "{combined}");
    let artifact: CrowdEntryJointPathArtifactV1 =
        serde_json::from_slice(&fs::read(&candidate).unwrap()).unwrap();
    artifact.validate_structure().unwrap();
    assert!(
        artifact
            .feature_spec
            .names
            .contains(&"bid_add_then_cancel_share".to_owned())
    );
    assert!(
        artifact
            .feature_spec
            .names
            .contains(&"ask_cancel_then_refill_share".to_owned())
    );
    assert!(
        !artifact
            .feature_spec
            .names
            .contains(&"suspected_spoof_liquidity".to_owned())
    );
    assert!(
        !artifact
            .feature_spec
            .names
            .contains(&"max_vacuum_score".to_owned())
    );
    assert_ne!(
        artifact.calibration.state,
        JointPathCalibrationStateV1::Accepted
    );
    assert!(
        artifact
            .calibration
            .blockers
            .iter()
            .any(|blocker| blocker.contains("20,000"))
    );
    assert!(report.is_file());
    assert_eq!(fs::read(&promoted).unwrap(), b"PROMOTED-SENTINEL");
    assert!(combined.contains("promoted:   unchanged"), "{combined}");
    assert!(
        fs::read_dir(&fixture.path)
            .unwrap()
            .filter_map(Result::ok)
            .all(|entry| !entry.file_name().to_string_lossy().contains(".tmp."))
    );
}

#[test]
fn validate_prints_rejected_candidate_blockers_and_returns_nonzero() {
    let fixture = FixtureDir::new();
    let candidate = fixture.path("candidate.json");
    fs::write(
        &candidate,
        serde_json::to_vec_pretty(&rejected_artifact()).unwrap(),
    )
    .unwrap();

    let output = joint_path_command()
        .args([
            "crowd-entry-joint-path",
            "validate",
            "--artifact",
            path(&candidate),
        ])
        .output()
        .unwrap();

    assert!(!output.status.success());
    let combined = format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(combined.contains("artifact-rejected-fixture"), "{combined}");
    assert!(
        combined.contains("calibrated Brier did not improve"),
        "{combined}"
    );
    assert!(combined.contains("rejected"), "{combined}");
    let restored: CrowdEntryJointPathArtifactV1 =
        serde_json::from_slice(&fs::read(candidate).unwrap()).unwrap();
    restored.validate_structure().unwrap();
}

fn joint_path_command() -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_trading_research"));
    command.current_dir(env!("CARGO_MANIFEST_DIR"));
    command
}

fn path(path: &Path) -> &str {
    path.to_str().expect("fixture path is UTF-8")
}

fn rejected_artifact() -> CrowdEntryJointPathArtifactV1 {
    CrowdEntryJointPathArtifactV1 {
        artifact_version: JOINT_PATH_ARTIFACT_VERSION.to_owned(),
        artifact_id: "artifact-rejected-fixture".to_owned(),
        protocol_version: JOINT_PATH_PROTOCOL_VERSION.to_owned(),
        protocol_hash: "sha256:rejected-fixture".to_owned(),
        frame_schema_version: JOINT_FRAME_SCHEMA_VERSION.to_owned(),
        built_at_ms: 1_800_000_000_000,
        training_start_ms: 1_700_000_000_000,
        training_cutoff_ms: 1_799_999_900_000,
        valid_until_ms: 1_800_086_400_000,
        feature_spec: JointPathFeatureSpecV1 {
            names: vec!["flow_decay_score".to_owned()],
            centers: vec![0.0],
            scales: vec![0.2],
            weights: vec![1.0],
        },
        blocks: vec![JointPathBlockV1 {
            block_id: "block-1".to_owned(),
            sequence_id: "run-1:sequence:0".to_owned(),
            anchor_features: vec![0.1],
            steps: vec![JointPathStepV1 {
                source_frame_index: 1,
                source_end_ts_ms: 1_799_999_800_000,
                log_return_5s: 0.0001,
                next_state_features: vec![0.2],
            }],
        }],
        min_effective_neighbors: 1.0,
        min_valid_paths: 1,
        calibration: JointPathCalibrationV1 {
            state: JointPathCalibrationStateV1::Rejected,
            method: Default::default(),
            intercept: 0.0,
            slope: 1.0,
            beta_log_one_minus_slope: 0.0,
            fitted_sample_count: 100,
            accepted_reason: None,
            blockers: vec!["calibrated Brier did not improve".to_owned()],
        },
        validation: JointPathValidationMetricsV1 {
            fold_count: 4,
            scored_sample_count: 100,
            raw_brier: Some(0.24),
            calibrated_brier: Some(0.24),
            raw_log_loss: Some(0.68),
            calibrated_log_loss: Some(0.68),
            v5_brier: Some(0.25),
            v5_log_loss: Some(0.69),
            baseline_brier: 0.25,
        },
    }
}

fn write_training_fixture(fixture: &FixtureDir) -> (PathBuf, PathBuf, PathBuf) {
    const STATE_HEADER: &str = "run_id,observation_id,event_cluster_id,sample_time,sample_type,price,data_confidence,execution_grade,cvd_trend,cvd_delta_10s,cvd_delta_60s,flow_state,flow_decay_score,price_change_10s_bps,price_change_30s_bps,price_change_60s_bps,depth_pressure,orderbook_age_ms,missing_feeds,depth_behavior_observed_at_ms,depth_behavior_window_secs,depth_behavior_row_count,bid_pulling_count,ask_pulling_count,bid_refill_count,ask_refill_count,execute_count,cancel_qty_est,add_qty,execute_qty_est,max_churn_score,max_vacuum_score,bid_add_then_cancel_qty,ask_add_then_cancel_qty,bid_cancel_then_refill_qty,ask_cancel_then_refill_qty,bid_add_then_cancel_share,ask_add_then_cancel_share,bid_cancel_then_refill_share,ask_cancel_then_refill_share,rapid_execution,suspected_spoof_liquidity";
    const MARKOUT_HEADER: &str = "observation_id,target_markout_time,horizon_sec,future_price,raw_markout_bps,volatility_60s_bps,markout_lag_ms,sample_type";
    let base = Utc.with_ymd_and_hms(2026, 8, 1, 0, 0, 0).single().unwrap();
    let mut state_rows = Vec::new();
    let mut markout_rows = Vec::new();
    for cluster in 0..15 {
        let direction = if cluster % 2 == 0 { 1.0 } else { -1.0 };
        let cluster_start = base + Duration::minutes(cluster * 30);
        for step in 0..40 {
            let signal_time = cluster_start + Duration::seconds(step * 5);
            let target_time = signal_time + Duration::seconds(600);
            let observation_id = format!("obs-{cluster}-{step}");
            let price = 100.0 + cluster as f64 * 0.1 + direction * step as f64 * 0.001;
            let data_confidence = if step % 2 == 0 { "High" } else { "Medium" };
            let cvd_60s = direction * (step as f64 + 1.0);
            let flow_decay = direction * (0.2 + step as f64 * 0.005);
            let return_10s = direction * (0.5 + step as f64 * 0.01);
            let return_30s = direction * (1.0 + step as f64 * 0.02);
            let return_60s = direction * (1.5 + step as f64 * 0.03);
            let orderbook_age_ms = 50 + step;
            let bid_pulling_count = 1 + step % 5;
            let ask_pulling_count = 1 + step % 3;
            let bid_refill_count = 1 + step % 4;
            let ask_refill_count = 1 + step % 6;
            let execute_count = 1 + step % 7;
            let cancel_qty = 10.0 + step as f64 * 0.3;
            let add_qty = 12.0 + step as f64 * 0.2;
            let execute_qty = 5.0 + step as f64 * 0.1;
            let bid_add_then_cancel_share = 0.05 + (step % 5) as f64 * 0.02;
            let ask_add_then_cancel_share = 0.03 + (step % 4) as f64 * 0.015;
            let bid_cancel_then_refill_share = 0.02 + (step % 6) as f64 * 0.01;
            let ask_cancel_then_refill_share = 0.04 + (step % 7) as f64 * 0.008;
            state_rows.push(format!(
                "run-cli,{observation_id},cluster-{cluster},{},periodic,{price:.6},{data_confidence},true,{},1.0,{cvd_60s:.6},AbsorbedFlow,{flow_decay:.6},{return_10s:.6},{return_30s:.6},{return_60s:.6},{},{orderbook_age_ms},,{},60,20,{bid_pulling_count},{ask_pulling_count},{bid_refill_count},{ask_refill_count},{execute_count},{cancel_qty:.6},{add_qty:.6},{execute_qty:.6},0.4,0.2,{:.6},{:.6},{:.6},{:.6},{bid_add_then_cancel_share:.6},{ask_add_then_cancel_share:.6},{bid_cancel_then_refill_share:.6},{ask_cancel_then_refill_share:.6},false,false",
                signal_time.to_rfc3339_opts(SecondsFormat::Millis, true),
                if direction > 0.0 { "Up" } else { "Down" },
                if direction > 0.0 { "BuyStrengthening" } else { "SellStrengthening" },
                signal_time.timestamp_millis(),
                bid_add_then_cancel_share * add_qty,
                ask_add_then_cancel_share * add_qty,
                bid_cancel_then_refill_share * cancel_qty,
                ask_cancel_then_refill_share * cancel_qty,
            ));
            markout_rows.push(format!(
                "{observation_id},{},600,{:.6},{:.6},{:.6},50,periodic",
                target_time.to_rfc3339_opts(SecondsFormat::Millis, true),
                price + direction,
                direction * 100.0,
                2.5 + step as f64 * 0.01,
            ));
        }
    }
    let states = fixture.path("training-states.csv");
    let markouts = fixture.path("training-markouts.csv");
    let v5 = fixture.path("training-v5.csv");
    fs::write(
        &states,
        format!("{STATE_HEADER}\n{}\n", state_rows.join("\n")),
    )
    .unwrap();
    fs::write(
        &markouts,
        format!("{MARKOUT_HEADER}\n{}\n", markout_rows.join("\n")),
    )
    .unwrap();
    fs::write(
        &v5,
        "signal_ts_ms,target_ts_ms,timely,raw_p_up,final_p_up,event_up\n",
    )
    .unwrap();
    (states, markouts, v5)
}
