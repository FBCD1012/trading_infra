use trading_system::{
    crowd_entry::{
        joint_path::{JOINT_FRAME_SCHEMA_VERSION, JointMarketFrameV1, JointPathFeatureSpecV1},
        joint_path_model::{
            JointPathCalibrationMethodV1, JointPathCalibrationStateV1, JointPathValidationMetricsV1,
        },
        joint_path_monte_carlo::JointPathSimulationConfig,
    },
    research::crowd_entry_joint_path::{
        calibration::{
            FoldPredictionV1, NestedCalibrationSelectionV1, fit_prior_fold_calibrator,
            select_nested_prior_calibration,
        },
        dataset::{
            JointFrameDatasetSummaryV1, JointFrameDatasetV1, JointFrameOutcomeV1,
            JointFrameSampleV1, JointFrameTargetV1,
        },
        report::{
            ArtifactAcceptanceConfigV1, evaluate_artifact_acceptance,
            evaluate_artifact_acceptance_for_selection,
        },
        training::{
            JOINT_PATH_TRAINING_FEATURE_NAMES_V2, JointPathTrainingConfigV1,
            V5ComparisonSampleV1, compute_artifact_id, compute_training_protocol_hash,
            train_joint_path_candidate,
        },
        walk_forward::PurgedWalkForwardConfigV1,
    },
};

fn predictions(fold_index: usize, count: usize) -> Vec<FoldPredictionV1> {
    (0..count)
        .map(|index| {
            let event_up = index % 2 == 0;
            FoldPredictionV1 {
                fold_index,
                signal_ts_ms: 1_800_000_000_000
                    + fold_index as i64 * 10_000_000
                    + index as i64 * 10_000,
                target_ts_ms: 1_800_000_600_000
                    + fold_index as i64 * 10_000_000
                    + index as i64 * 10_000,
                raw_p_up: if event_up { 0.9 } else { 0.1 },
                event_up,
                calibrated_p_up: None,
            }
        })
        .collect()
}

fn accepted_metrics() -> JointPathValidationMetricsV1 {
    JointPathValidationMetricsV1 {
        fold_count: 4,
        scored_sample_count: 240,
        raw_brier: Some(0.23),
        calibrated_brier: Some(0.21),
        raw_log_loss: Some(0.66),
        calibrated_log_loss: Some(0.62),
        v5_brier: Some(0.31),
        v5_log_loss: Some(0.79),
        baseline_brier: 0.25,
    }
}

fn acceptance_config() -> ArtifactAcceptanceConfigV1 {
    ArtifactAcceptanceConfigV1 {
        min_folds: 4,
        min_scored_samples: 200,
        material_improvement: 0.001,
    }
}

#[test]
fn calibrator_is_fit_only_from_prior_fold_predictions() {
    let mut rows = predictions(0, 60);
    rows.extend(predictions(1, 60));
    rows.extend(predictions(2, 60));

    let model = fit_prior_fold_calibrator(&rows, 1, 50)
        .unwrap()
        .expect("fold zero should be sufficient");

    assert_eq!(model.fitted_sample_count, 60);
    assert_eq!(model.trained_through_fold, 0);
    assert_eq!(model.trained_through_target_ms, rows[59].target_ts_ms);
}

fn nested_calibration_rows() -> Vec<FoldPredictionV1> {
    let probability_outcomes = [
        (0.05, 3usize, 100usize),
        (0.20, 11, 100),
        (0.45, 35, 100),
        (0.70, 81, 100),
        (0.92, 99, 100),
    ];
    let mut rows = Vec::new();
    for fold_index in 0..4 {
        let mut index = 0usize;
        for (raw_p_up, up_count, count) in probability_outcomes {
            for repetition in 0..count {
                rows.push(FoldPredictionV1 {
                    fold_index,
                    signal_ts_ms: 1_800_000_000_000
                        + fold_index as i64 * 10_000_000
                        + index as i64 * 10_000,
                    target_ts_ms: 1_800_000_600_000
                        + fold_index as i64 * 10_000_000
                        + index as i64 * 10_000,
                    raw_p_up,
                    event_up: repetition < up_count,
                    calibrated_p_up: None,
                });
                index += 1;
            }
        }
    }
    rows
}

fn nested_regime_shift_rows() -> Vec<FoldPredictionV1> {
    let mut rows = Vec::new();
    for fold_index in 0..3 {
        for index in 0..100 {
            let event_up = index % 2 == 0;
            let correct_probability = if event_up { 0.9 } else { 0.1 };
            let raw_p_up = if fold_index == 0 {
                1.0 - correct_probability
            } else {
                correct_probability
            };
            rows.push(FoldPredictionV1 {
                fold_index,
                signal_ts_ms: 1_800_000_000_000
                    + fold_index as i64 * 10_000_000
                    + index as i64 * 10_000,
                target_ts_ms: 1_800_000_600_000
                    + fold_index as i64 * 10_000_000
                    + index as i64 * 10_000,
                raw_p_up,
                event_up,
                calibrated_p_up: None,
            });
        }
    }
    rows
}

#[test]
fn nested_calibration_selection_never_reads_current_outer_labels() {
    let mut first = nested_calibration_rows();
    let mut second = first.clone();
    for row in first.iter_mut().filter(|row| row.fold_index == 3) {
        row.event_up = false;
    }
    for row in second.iter_mut().filter(|row| row.fold_index == 3) {
        row.event_up = true;
    }

    let selected_first = select_nested_prior_calibration(&first, 3, 40, 0.000_001).unwrap();
    let selected_second = select_nested_prior_calibration(&second, 3, 40, 0.000_001).unwrap();

    assert_eq!(selected_first, selected_second);
    assert_eq!(selected_first.trained_through_fold, Some(2));
}

#[test]
fn nested_calibration_selects_beta_only_from_prior_inner_oos_evidence() {
    let selection =
        select_nested_prior_calibration(&nested_calibration_rows(), 3, 40, 0.000_001).unwrap();

    assert_eq!(
        selection.method,
        JointPathCalibrationMethodV1::Beta,
        "selection evidence: {selection:?}"
    );
    assert!(selection.inner_fold_count >= 2);
    let beta = selection
        .candidate_evidence
        .iter()
        .find(|evidence| evidence.method == JointPathCalibrationMethodV1::Beta)
        .expect("Beta evidence must be reported");
    assert!(beta.brier < selection.identity_brier.unwrap());
    assert!(beta.log_loss < selection.identity_log_loss.unwrap());
    assert!(selection.selection_blockers.is_empty());
}

#[test]
fn nested_calibration_keeps_identity_when_fitted_methods_lack_material_oos_gain() {
    let selection =
        select_nested_prior_calibration(&nested_regime_shift_rows(), 3, 40, 0.000_001).unwrap();

    assert_eq!(selection.method, JointPathCalibrationMethodV1::Identity);
    assert!(selection.intercept.abs() <= f64::EPSILON);
    assert!((selection.slope - 1.0).abs() <= f64::EPSILON);
    assert!(selection.candidate_evidence.iter().all(|evidence| {
        evidence.brier > selection.identity_brier.unwrap()
            && evidence.log_loss > selection.identity_log_loss.unwrap()
    }));
    assert!(
        selection
            .selection_blockers
            .iter()
            .any(|blocker| blocker.contains("material"))
    );
}

#[test]
fn rejected_calibrator_cannot_mark_artifact_accepted() {
    let mut metrics = accepted_metrics();
    metrics.calibrated_log_loss = Some(0.70);

    let calibration =
        evaluate_artifact_acceptance(&metrics, Some((-0.1, 0.8, 240)), acceptance_config());

    assert_eq!(calibration.state, JointPathCalibrationStateV1::Rejected);
    assert!(
        calibration
            .blockers
            .iter()
            .any(|blocker| blocker.contains("log loss"))
    );
}

#[test]
fn accepted_calibration_must_not_worsen_either_metric() {
    let metrics = accepted_metrics();

    let calibration =
        evaluate_artifact_acceptance(&metrics, Some((-0.1, 0.8, 240)), acceptance_config());

    assert_eq!(calibration.state, JointPathCalibrationStateV1::Accepted);
    assert!(metrics.calibrated_brier.unwrap() <= metrics.raw_brier.unwrap());
    assert!(metrics.calibrated_log_loss.unwrap() <= metrics.raw_log_loss.unwrap());
    assert!(calibration.blockers.is_empty());
}

#[test]
fn nested_calibration_acceptance_requires_material_gain_on_both_metrics() {
    let mut metrics = accepted_metrics();
    metrics.calibrated_brier = Some(metrics.raw_brier.unwrap() - 0.02);
    metrics.calibrated_log_loss = Some(metrics.raw_log_loss.unwrap() - 0.000_01);

    let calibration =
        evaluate_artifact_acceptance(&metrics, Some((-0.1, 0.8, 240)), acceptance_config());

    assert_eq!(calibration.state, JointPathCalibrationStateV1::Rejected);
    assert!(
        calibration
            .blockers
            .iter()
            .any(|blocker| blocker.contains("material"))
    );
}

#[test]
fn nested_calibration_identity_can_pass_when_raw_probability_passes_every_data_gate() {
    let mut metrics = accepted_metrics();
    metrics.raw_brier = Some(0.20);
    metrics.calibrated_brier = Some(0.20);
    metrics.raw_log_loss = Some(0.59);
    metrics.calibrated_log_loss = Some(0.59);
    let selection = NestedCalibrationSelectionV1 {
        method: JointPathCalibrationMethodV1::Identity,
        fitted_sample_count: 240,
        trained_through_fold: Some(3),
        trained_through_target_ms: Some(1_800_000_600_000),
        inner_fold_count: 3,
        selection_blockers: vec![
            "no fitted calibrator achieved material improvement; Identity retained".to_owned(),
        ],
        ..NestedCalibrationSelectionV1::default()
    };

    let calibration =
        evaluate_artifact_acceptance_for_selection(&metrics, Some(&selection), acceptance_config());

    assert_eq!(calibration.state, JointPathCalibrationStateV1::Accepted);
    assert_eq!(calibration.method, JointPathCalibrationMethodV1::Identity);
    assert!(calibration.blockers.is_empty());
}

#[test]
fn missing_v5_comparison_keeps_artifact_in_research_state() {
    let mut metrics = accepted_metrics();
    metrics.v5_brier = None;
    metrics.v5_log_loss = None;

    let calibration =
        evaluate_artifact_acceptance(&metrics, Some((-0.1, 0.8, 240)), acceptance_config());

    assert_eq!(calibration.state, JointPathCalibrationStateV1::Rejected);
    assert!(
        calibration
            .blockers
            .iter()
            .any(|blocker| blocker.contains("v5"))
    );
}

#[test]
fn artifact_id_changes_when_training_cutoff_or_protocol_changes() {
    let spec = JointPathFeatureSpecV1 {
        names: vec!["flow_decay_score".to_owned()],
        centers: vec![0.0],
        scales: vec![0.2],
        weights: vec![1.0],
    };

    let original = compute_artifact_id("sha256:protocol-a", 1_800_000_000_000, &spec);
    let later_cutoff = compute_artifact_id("sha256:protocol-a", 1_800_000_005_000, &spec);
    let new_protocol = compute_artifact_id("sha256:protocol-b", 1_800_000_000_000, &spec);

    assert_ne!(original, later_cutoff);
    assert_ne!(original, new_protocol);
    assert!(original.starts_with("sha256:"));
}

#[test]
fn training_protocol_hash_ignores_build_timestamp() {
    let mut first = synthetic_training_config();
    let mut second = first.clone();
    second.built_at_ms += 86_400_000;

    assert_eq!(
        compute_training_protocol_hash(&first),
        compute_training_protocol_hash(&second)
    );

    first.block_steps += 1;
    assert_ne!(
        compute_training_protocol_hash(&first),
        compute_training_protocol_hash(&second)
    );
}

#[test]
fn v6_training_selects_continuous_lifecycle_features_not_saturated_proxies() {
    for required in [
        "bid_add_then_cancel_share",
        "ask_add_then_cancel_share",
        "bid_cancel_then_refill_share",
        "ask_cancel_then_refill_share",
        "bid_pulling_share",
        "ask_pulling_share",
        "bid_refill_share",
        "ask_refill_share",
        "cancel_to_execute_log_ratio",
        "add_to_cancel_log_ratio",
        "execution_share",
    ] {
        assert!(JOINT_PATH_TRAINING_FEATURE_NAMES_V2.contains(&required));
    }
    for excluded in [
        "suspected_spoof_liquidity",
        "rapid_execution",
        "max_churn_score",
        "max_vacuum_score",
    ] {
        assert!(!JOINT_PATH_TRAINING_FEATURE_NAMES_V2.contains(&excluded));
    }
}

#[test]
fn candidate_training_rejects_selected_zero_variance_feature_by_name() {
    let dataset = synthetic_dataset();
    let mut config = synthetic_training_config();
    config.feature_names = vec!["flow_decay_score".to_owned(), "data_quality".to_owned()];

    let error = train_joint_path_candidate(&dataset, &[], config).unwrap_err();
    let message = error.to_string();

    assert!(message.contains("data_quality"), "{message}");
    assert!(message.contains("zero variance"), "{message}");
}

#[test]
fn candidate_training_runs_simulation_and_uses_only_prior_fold_calibration() {
    let dataset = synthetic_dataset();
    let config = synthetic_training_config();

    let output = train_joint_path_candidate(&dataset, &[], config).unwrap();

    output.artifact.validate_structure().unwrap();
    assert_eq!(output.report.fold_reports.len(), 4);
    assert!(output.report.oos_predictions.len() >= 20);
    for fold in &output.report.fold_reports {
        if let Some(trained_through_fold) = fold.calibration_trained_through_fold {
            assert!(trained_through_fold < fold.fold_index);
        }
    }
    assert_ne!(
        output.artifact.calibration.state,
        JointPathCalibrationStateV1::Accepted,
        "missing v5 comparison must keep the candidate research-only"
    );
}

#[test]
fn configured_folds_do_not_substitute_for_effective_scored_folds() {
    let dataset = synthetic_dataset();
    let mut config = synthetic_training_config();
    config.min_calibration_samples = 20;

    let output = train_joint_path_candidate(&dataset, &[], config).unwrap();

    assert_eq!(output.report.configured_fold_count, 4);
    assert_eq!(output.report.validation.fold_count, 1);
    assert_eq!(
        output
            .report
            .fold_reports
            .iter()
            .filter(|fold| fold.calibrated_prediction_count > 0)
            .count(),
        1
    );
    assert!(
        output
            .report
            .calibration
            .blockers
            .iter()
            .any(|blocker| blocker.contains("effective scored folds")),
        "configured folds must not satisfy the effective-fold gate: {:?}",
        output.report.calibration.blockers
    );
}

#[test]
fn partial_v5_timestamp_coverage_is_not_reported_as_a_comparison() {
    let dataset = synthetic_dataset();
    let config = synthetic_training_config();
    let first = train_joint_path_candidate(&dataset, &[], config.clone()).unwrap();
    let prediction = first
        .report
        .oos_predictions
        .iter()
        .find(|prediction| prediction.calibrated_p_up.is_some())
        .expect("synthetic training should produce scored predictions");
    let partial_v5 = vec![V5ComparisonSampleV1 {
        signal_ts_ms: prediction.signal_ts_ms,
        target_ts_ms: prediction.target_ts_ms,
        p_up: 0.5,
        event_up: prediction.event_up,
    }];

    let output = train_joint_path_candidate(&dataset, &partial_v5, config).unwrap();

    assert_eq!(output.artifact.validation.v5_brier, None);
    assert_eq!(output.artifact.validation.v5_log_loss, None);
    assert!(
        output
            .artifact
            .calibration
            .blockers
            .iter()
            .any(|blocker| blocker.contains("v5"))
    );
}

fn synthetic_training_config() -> JointPathTrainingConfigV1 {
    JointPathTrainingConfigV1 {
        walk_forward: PurgedWalkForwardConfigV1 {
            fold_count: 4,
            purge_ms: 600_000,
            max_block_ms: 10_000,
            min_training_samples: 8,
            min_validation_samples: 8,
        },
        simulation: JointPathSimulationConfig {
            paths: 64,
            horizon_steps: 4,
            min_block_steps: 2,
            max_block_steps: 2,
            max_neighbors: 16,
            distance_temperature: 1.0,
            tie_epsilon: 1e-12,
        },
        block_steps: 2,
        feature_names: vec!["flow_decay_score".to_owned()],
        min_effective_neighbors: 0.9,
        min_valid_paths: 50,
        min_calibration_samples: 8,
        artifact_validity_ms: 86_400_000,
        acceptance: ArtifactAcceptanceConfigV1 {
            min_folds: 4,
            min_scored_samples: 20,
            material_improvement: 0.000_001,
        },
        seed: 91,
        built_at_ms: 1_800_000_000_000,
    }
}

fn synthetic_dataset() -> JointFrameDatasetV1 {
    let base_ts_ms = 1_700_000_000_000_i64;
    let mut samples = Vec::new();
    for cluster in 0..15 {
        let cluster_start = base_ts_ms + cluster as i64 * 1_800_000;
        let direction = if cluster % 2 == 0 { 1.0 } else { -1.0 };
        for step in 0..5 {
            let signal_ts_ms = cluster_start + step as i64 * 5_000;
            samples.push(JointFrameSampleV1 {
                run_id: "synthetic-run".to_owned(),
                observation_id: format!("cluster-{cluster}-step-{step}"),
                event_cluster_id: format!("cluster-{cluster}"),
                frame: JointMarketFrameV1 {
                    schema_version: JOINT_FRAME_SCHEMA_VERSION.to_owned(),
                    sequence_id: format!("synthetic-run:sequence:{cluster}"),
                    frame_index: step,
                    end_ts_ms: signal_ts_ms,
                    mid_price: 100.0 + direction * step as f64 * 0.1,
                    log_return_5s: direction * 0.001,
                    return_10s: direction * 0.002,
                    return_30s: direction * 0.003,
                    return_60s: direction * 0.004,
                    aggressive_buy_qty: None,
                    aggressive_sell_qty: None,
                    trade_qty: None,
                    cvd_60s: direction * 5.0,
                    flow_imbalance: None,
                    flow_state: "AbsorbedFlow".to_owned(),
                    flow_decay_score: direction,
                    cvd_trend: if direction > 0.0 { "Up" } else { "Down" }.to_owned(),
                    bid_depth_near: None,
                    ask_depth_near: None,
                    depth_pressure: direction,
                    spread_bps: None,
                    order_book_age_ms: 50,
                    realized_volatility: 0.001,
                    jump_score: 1.0,
                    data_quality: 1.0,
                    depth_behavior: None,
                    open_interest: None,
                    open_interest_change: None,
                    liquidation_buy_qty: None,
                    liquidation_sell_qty: None,
                },
                target: JointFrameTargetV1 {
                    target_ts_ms: signal_ts_ms + 600_000,
                    future_price: 100.0 + direction,
                    raw_markout_bps: direction * 100.0,
                    outcome: if direction > 0.0 {
                        JointFrameOutcomeV1::Up
                    } else {
                        JointFrameOutcomeV1::Down
                    },
                },
            });
        }
    }
    JointFrameDatasetV1 {
        summary: JointFrameDatasetSummaryV1 {
            kept_frames: samples.len(),
            ..JointFrameDatasetSummaryV1::default()
        },
        samples,
    }
}
