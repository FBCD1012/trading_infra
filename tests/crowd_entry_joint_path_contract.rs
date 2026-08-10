use trading_system::crowd_entry::{
    joint_path::{
        JOINT_FRAME_SCHEMA_VERSION, JOINT_PATH_PROTOCOL_VERSION, JointDepthBehaviorStateV1,
        JointMarketFrameV1, JointPathBlockV1, JointPathFeatureSpecV1, JointPathStepV1,
    },
    joint_path_model::{
        CrowdEntryJointPathArtifactV1, JOINT_PATH_ARTIFACT_VERSION, JointPathCalibrationMethodV1,
        JointPathCalibrationStateV1, JointPathCalibrationV1, JointPathValidationMetricsV1,
        apply_joint_path_calibration,
    },
};

fn valid_frame() -> JointMarketFrameV1 {
    JointMarketFrameV1 {
        schema_version: JOINT_FRAME_SCHEMA_VERSION.to_owned(),
        sequence_id: "run-1:sequence-1".to_owned(),
        frame_index: 7,
        end_ts_ms: 1_800_000_000_000,
        mid_price: 65_000.0,
        log_return_5s: 0.0001,
        return_10s: 0.0002,
        return_30s: 0.0003,
        return_60s: 0.0004,
        aggressive_buy_qty: Some(12.0),
        aggressive_sell_qty: Some(8.0),
        trade_qty: Some(20.0),
        cvd_60s: 4.0,
        flow_imbalance: Some(0.2),
        flow_state: "AbsorbedFlow".to_owned(),
        flow_decay_score: 0.4,
        cvd_trend: "Up".to_owned(),
        bid_depth_near: Some(120.0),
        ask_depth_near: Some(100.0),
        depth_pressure: 0.090_909,
        spread_bps: Some(0.3),
        order_book_age_ms: 50,
        realized_volatility: 0.0012,
        jump_score: 0.4,
        data_quality: 0.98,
        depth_behavior: None,
        open_interest: None,
        open_interest_change: None,
        liquidation_buy_qty: None,
        liquidation_sell_qty: None,
    }
}

#[test]
fn lifecycle_semantics_use_new_frame_and_protocol_versions() {
    assert_eq!(JOINT_FRAME_SCHEMA_VERSION, "crowd_entry_joint_frame.v3");
    assert_eq!(
        JOINT_PATH_PROTOCOL_VERSION,
        "crowd_entry_joint_path_mc.v6.2"
    );
}

fn accepted_artifact_fixture() -> CrowdEntryJointPathArtifactV1 {
    CrowdEntryJointPathArtifactV1 {
        artifact_version: JOINT_PATH_ARTIFACT_VERSION.to_owned(),
        artifact_id: "artifact-20260810".to_owned(),
        protocol_version: JOINT_PATH_PROTOCOL_VERSION.to_owned(),
        protocol_hash: "sha256:fixture".to_owned(),
        frame_schema_version: JOINT_FRAME_SCHEMA_VERSION.to_owned(),
        built_at_ms: 1_799_999_900_000,
        training_start_ms: 1_700_000_000_000,
        training_cutoff_ms: 1_799_999_800_000,
        valid_until_ms: 1_800_086_400_000,
        feature_spec: JointPathFeatureSpecV1 {
            names: vec!["flow_imbalance".to_owned(), "depth_pressure".to_owned()],
            centers: vec![0.0, 0.0],
            scales: vec![0.3, 0.2],
            weights: vec![1.0, 0.8],
        },
        blocks: vec![JointPathBlockV1 {
            block_id: "block-1".to_owned(),
            sequence_id: "run-1:sequence-1".to_owned(),
            anchor_features: vec![0.2, 0.09],
            steps: vec![JointPathStepV1 {
                source_frame_index: 7,
                source_end_ts_ms: 1_799_999_700_000,
                log_return_5s: 0.0001,
                next_state_features: vec![0.21, 0.10],
            }],
        }],
        min_effective_neighbors: 1.0,
        min_valid_paths: 1_000,
        calibration: JointPathCalibrationV1 {
            state: JointPathCalibrationStateV1::Accepted,
            method: JointPathCalibrationMethodV1::Platt,
            intercept: -0.1,
            slope: 0.8,
            beta_log_one_minus_slope: 0.0,
            fitted_sample_count: 500,
            accepted_reason: Some("purged OOS metrics improved".to_owned()),
            blockers: Vec::new(),
        },
        validation: JointPathValidationMetricsV1 {
            fold_count: 4,
            scored_sample_count: 400,
            raw_brier: Some(0.23),
            calibrated_brier: Some(0.22),
            raw_log_loss: Some(0.66),
            calibrated_log_loss: Some(0.64),
            v5_brier: Some(0.31),
            v5_log_loss: Some(0.79),
            baseline_brier: 0.25,
        },
    }
}

#[test]
fn joint_frame_rejects_non_finite_required_features() {
    let mut frame = valid_frame();
    frame.log_return_5s = f64::NAN;

    let error = frame.validate().unwrap_err();

    assert!(error.to_string().contains("log_return_5s"));
}

#[test]
fn joint_frame_accepts_signed_flow_decay_score_from_v4_history() {
    let mut frame = valid_frame();
    frame.flow_decay_score = -0.4;

    frame.validate().unwrap();
}

#[test]
fn joint_frame_rejects_future_depth_behavior() {
    let mut frame = valid_frame();
    frame.depth_behavior = Some(JointDepthBehaviorStateV1 {
        observed_at_ms: frame.end_ts_ms + 1,
        source_window_secs: 1,
        bid_pulling_share: 0.3,
        ask_pulling_share: 0.1,
        bid_refill_share: 0.2,
        ask_refill_share: 0.1,
        cancel_to_execute_log_ratio: 0.4,
        add_to_cancel_log_ratio: -0.2,
        execution_share: 0.2,
        bid_add_then_cancel_share: 0.35,
        ask_add_then_cancel_share: 0.10,
        bid_cancel_then_refill_share: 0.05,
        ask_cancel_then_refill_share: 0.20,
        max_churn_score: 0.6,
        max_vacuum_score: 0.4,
        rapid_execution: true,
        suspected_spoof_liquidity: true,
    });

    let error = frame.validate().unwrap_err();

    assert!(error.to_string().contains("after frame cutoff"));
}

#[test]
fn joint_frame_round_trip_preserves_side_specific_lifecycle_shares() {
    let mut frame = valid_frame();
    frame.depth_behavior = Some(JointDepthBehaviorStateV1 {
        observed_at_ms: frame.end_ts_ms,
        source_window_secs: 5,
        bid_pulling_share: 0.3,
        ask_pulling_share: 0.1,
        bid_refill_share: 0.2,
        ask_refill_share: 0.1,
        cancel_to_execute_log_ratio: 0.4,
        add_to_cancel_log_ratio: -0.2,
        execution_share: 0.2,
        bid_add_then_cancel_share: 0.35,
        ask_add_then_cancel_share: 0.10,
        bid_cancel_then_refill_share: 0.05,
        ask_cancel_then_refill_share: 0.20,
        max_churn_score: 0.6,
        max_vacuum_score: 0.4,
        rapid_execution: true,
        suspected_spoof_liquidity: true,
    });

    let restored: JointMarketFrameV1 =
        serde_json::from_slice(&serde_json::to_vec(&frame).unwrap()).unwrap();
    let depth = restored.depth_behavior.unwrap();

    assert_eq!(depth.bid_add_then_cancel_share, 0.35);
    assert_eq!(depth.ask_add_then_cancel_share, 0.10);
    assert_eq!(depth.bid_cancel_then_refill_share, 0.05);
    assert_eq!(depth.ask_cancel_then_refill_share, 0.20);
}

#[test]
fn optional_oi_and_liquidation_remain_missing_after_round_trip() {
    let frame = valid_frame();

    let json = serde_json::to_vec(&frame).unwrap();
    let restored: JointMarketFrameV1 = serde_json::from_slice(&json).unwrap();

    assert_eq!(restored.open_interest, None);
    assert_eq!(restored.open_interest_change, None);
    assert_eq!(restored.liquidation_buy_qty, None);
    assert_eq!(restored.liquidation_sell_qty, None);
}

#[test]
fn artifact_round_trip_preserves_protocol_identity() {
    let artifact = accepted_artifact_fixture();

    let json = serde_json::to_vec(&artifact).unwrap();
    let restored: CrowdEntryJointPathArtifactV1 = serde_json::from_slice(&json).unwrap();

    assert_eq!(restored.artifact_id, artifact.artifact_id);
    assert_eq!(restored.protocol_version, JOINT_PATH_PROTOCOL_VERSION);
    restored.validate_structure().unwrap();
}

#[test]
fn calibration_method_defaults_old_artifacts_to_platt() {
    let artifact = accepted_artifact_fixture();
    let mut json = serde_json::to_value(&artifact).unwrap();
    let calibration = json
        .get_mut("calibration")
        .and_then(serde_json::Value::as_object_mut)
        .unwrap();
    calibration.remove("method");
    calibration.remove("beta_log_one_minus_slope");

    let restored: CrowdEntryJointPathArtifactV1 = serde_json::from_value(json).unwrap();

    assert_eq!(
        restored.calibration.method,
        JointPathCalibrationMethodV1::Platt
    );
    let linear = -0.1 + 0.8 * (0.7_f64 / 0.3).ln();
    let expected = 1.0 / (1.0 + (-linear).exp());
    let actual = apply_joint_path_calibration(0.7, &restored.calibration).unwrap();
    assert!((actual - expected).abs() < 1e-12);
}

#[test]
fn calibration_method_runtime_applies_serialized_beta_parameters_exactly() {
    let mut calibration = accepted_artifact_fixture().calibration;
    calibration.method = JointPathCalibrationMethodV1::Beta;
    calibration.intercept = -0.2;
    calibration.slope = 1.4;
    calibration.beta_log_one_minus_slope = -0.7;

    let probability = 0.7_f64;
    let linear = -0.2 + 1.4 * probability.ln() - 0.7 * (1.0 - probability).ln();
    let expected = 1.0 / (1.0 + (-linear).exp());
    let actual = apply_joint_path_calibration(probability, &calibration).unwrap();

    assert!((actual - expected).abs() < 1e-12);

    calibration.method = JointPathCalibrationMethodV1::Identity;
    calibration.intercept = 0.0;
    calibration.slope = 1.0;
    calibration.beta_log_one_minus_slope = 0.0;
    assert_eq!(
        apply_joint_path_calibration(0.0, &calibration).unwrap(),
        0.0
    );
}

#[test]
fn incompatible_schema_fails_closed() {
    let mut artifact = accepted_artifact_fixture();
    artifact.frame_schema_version = "future-schema".to_owned();

    let error = artifact
        .validate_for_runtime(1_800_000_000_000)
        .unwrap_err();

    assert!(error.to_string().contains("frame schema"));
}

#[test]
fn rejected_candidate_is_inspectable_but_cannot_run_formally() {
    let mut artifact = accepted_artifact_fixture();
    artifact.calibration.state = JointPathCalibrationStateV1::Rejected;
    artifact
        .calibration
        .blockers
        .push("calibrated Brier did not improve".to_owned());

    artifact.validate_structure().unwrap();
    let error = artifact
        .validate_for_runtime(1_800_000_000_000)
        .unwrap_err();

    assert!(error.to_string().contains("calibration"));
}

#[test]
fn artifact_rejects_feature_vector_length_mismatch() {
    let mut artifact = accepted_artifact_fixture();
    artifact.blocks[0].steps[0].next_state_features.pop();

    let error = artifact.validate_structure().unwrap_err();

    assert!(error.to_string().contains("next_state_features"));
}
