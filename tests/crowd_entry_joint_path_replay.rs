use trading_system::{
    crowd_entry::joint_path_model::{JointPathCalibrationStateV1, JointPathValidationMetricsV1},
    research::crowd_entry_joint_path::{
        report::{
            ArtifactAcceptanceConfigV1, ReplayObservationV1, build_replay_analysis,
            evaluate_artifact_acceptance,
        },
        training::V5ComparisonSampleV1,
    },
};

fn observation(
    fold_index: usize,
    signal_ts_ms: i64,
    calibrated_p_up: f64,
    event_up: bool,
) -> ReplayObservationV1 {
    ReplayObservationV1 {
        event_cluster_id: format!("cluster-{signal_ts_ms}"),
        fold_index,
        signal_ts_ms,
        target_ts_ms: signal_ts_ms + 600_000,
        raw_p_up: calibrated_p_up,
        calibrated_p_up,
        event_up,
        realized_volatility: if fold_index % 2 == 0 { 0.0005 } else { 0.002 },
        session: if fold_index % 2 == 0 { "asia" } else { "us" }.to_owned(),
        data_quality: if fold_index % 2 == 0 { 0.95 } else { 0.7 },
        effective_neighbor_count: 12.0 + fold_index as f64,
        valid_paths: 19_500 + fold_index,
        model_ready_delay_ms: 40 + fold_index as u64,
    }
}

#[test]
fn repeated_frames_from_one_cluster_count_as_one_independent_event() {
    let base_ts_ms = 1_800_000_000_000;
    let mut rows = vec![
        observation(0, base_ts_ms, 0.8, true),
        observation(0, base_ts_ms + 5_000, 0.7, true),
        observation(0, base_ts_ms + 10_000, 0.6, true),
    ];
    for row in &mut rows {
        row.event_cluster_id = "shared-cluster".to_owned();
        row.session = "asia".to_owned();
        row.realized_volatility = 0.0005;
    }
    let v5 = rows
        .iter()
        .map(|row| V5ComparisonSampleV1 {
            signal_ts_ms: row.signal_ts_ms,
            target_ts_ms: row.target_ts_ms,
            p_up: 0.55,
            event_up: row.event_up,
        })
        .collect::<Vec<_>>();

    let report = build_replay_analysis(&rows, &v5);

    assert_eq!(report.coverage.independent_event_count, 1);
    assert_eq!(report.coverage.distinct_utc_days, 1);
    assert_eq!(report.coverage.session_counts.get("asia"), Some(&1));
    assert_eq!(report.coverage.volatility_counts.get("low"), Some(&1));
    assert_eq!(report.coverage.exact_pair_count, 1);
}

#[test]
fn v5_comparison_requires_identical_signal_and_target_timestamps() {
    let rows = vec![
        observation(0, 1_800_000_000_000, 0.8, true),
        observation(1, 1_800_001_000_000, 0.2, false),
    ];
    let v5 = vec![
        V5ComparisonSampleV1 {
            signal_ts_ms: rows[0].signal_ts_ms,
            target_ts_ms: rows[0].target_ts_ms,
            p_up: 0.6,
            event_up: true,
        },
        V5ComparisonSampleV1 {
            signal_ts_ms: rows[1].signal_ts_ms,
            target_ts_ms: rows[1].target_ts_ms + 5_000,
            p_up: 0.4,
            event_up: false,
        },
    ];

    let report = build_replay_analysis(&rows, &v5);

    assert_eq!(report.same_timestamp_v5.matched_rows, 1);
    assert_eq!(report.same_timestamp_v5.target_mismatch_rows, 1);
    assert_eq!(report.same_timestamp_v5.missing_rows, 1);
    assert!(!report.same_timestamp_v5.complete);
    assert_eq!(report.v5_same_timestamp, None);
}

#[test]
fn replay_report_contains_baseline_reliability_and_required_slices() {
    let rows = vec![
        observation(0, 1_800_000_000_000, 0.8, true),
        observation(0, 1_800_001_000_000, 0.7, false),
        observation(1, 1_800_002_000_000, 0.2, false),
        observation(1, 1_800_003_000_000, 0.3, true),
    ];
    let v5 = rows
        .iter()
        .map(|row| V5ComparisonSampleV1 {
            signal_ts_ms: row.signal_ts_ms,
            target_ts_ms: row.target_ts_ms,
            p_up: 0.5,
            event_up: row.event_up,
        })
        .collect::<Vec<_>>();

    let report = build_replay_analysis(&rows, &v5);

    assert_eq!(report.baseline_brier, 0.25);
    assert!(report.raw_v6.is_some());
    assert!(report.calibrated_v6.is_some());
    assert!(report.v5_same_timestamp.is_some());
    assert!(!report.reliability_bins.is_empty());
    assert!(report.expected_calibration_error.is_some());
    for dimension in [
        "fold",
        "regime",
        "direction",
        "volatility",
        "session",
        "data_quality",
    ] {
        assert!(
            report
                .slices
                .iter()
                .any(|slice| slice.dimension == dimension),
            "missing {dimension} slice"
        );
    }
    assert_eq!(report.wrong_predictions_by_confidence.len(), 3);
    assert!(report.effective_neighbor_count.p50.is_some());
    assert!(report.valid_paths.p95.is_some());
    assert!(report.model_ready_to_freeze_delay_ms.p50.is_some());
}

#[test]
fn every_failed_hard_criterion_prevents_promotion_and_is_reported() {
    let metrics = JointPathValidationMetricsV1 {
        fold_count: 3,
        scored_sample_count: 100,
        raw_brier: Some(0.24),
        calibrated_brier: Some(0.26),
        raw_log_loss: Some(0.65),
        calibrated_log_loss: Some(0.70),
        v5_brier: Some(0.25),
        v5_log_loss: Some(0.68),
        baseline_brier: 0.25,
    };

    let calibration = evaluate_artifact_acceptance(
        &metrics,
        None,
        ArtifactAcceptanceConfigV1 {
            min_folds: 4,
            min_scored_samples: 200,
            material_improvement: 0.001,
        },
    );

    assert_eq!(
        calibration.state,
        JointPathCalibrationStateV1::InsufficientData
    );
    for fragment in [
        "effective scored folds",
        "scored samples",
        "calibration model",
        "Brier is worse",
        "log loss is worse",
        "0.5 baseline",
        "does not beat v5",
    ] {
        assert!(
            calibration
                .blockers
                .iter()
                .any(|item| item.contains(fragment)),
            "missing blocker containing {fragment:?}: {:?}",
            calibration.blockers
        );
    }
}
