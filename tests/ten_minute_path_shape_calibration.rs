use std::collections::{BTreeMap, BTreeSet};

use trading_system::research::ten_minute_path_risk::{
    ExcursionCalibrationSample, ExcursionQuantileOffsets, PATH_RISK_DATASET_SCHEMA_VERSION,
    PATH_RISK_FEATURE_NAMES, PathDistributionPrediction, PathRiskDataset, PathRiskDatasetManifest,
    PathRiskDatasetRow, PathRiskPathPoint, PathRiskPhase, PathRiskSourceProvenance,
    PathRiskStructuralFold, PathShapeCalibrationConfig, PredictedPathQuantiles,
    PredictedTouchCurve, apply_excursion_calibration, evaluate_path_shape_calibration_folds,
    fit_excursion_calibration_offsets, plan_path_shape_calibration_slice,
};

#[test]
fn excursion_calibration_changes_only_monotone_nonnegative_excursion_quantiles() {
    let prediction = PathDistributionPrediction {
        model_version: "path-shape-test".to_string(),
        phase: PathRiskPhase::Seconds120,
        material_move_bps: 4.0,
        upper_excursion: PredictedPathQuantiles {
            p50: 3.0,
            p80: 4.0,
            p95: 5.0,
        },
        lower_excursion: PredictedPathQuantiles {
            p50: 2.0,
            p80: 3.0,
            p95: 4.0,
        },
        upper_time: PredictedPathQuantiles {
            p50: 10_000.0,
            p80: 20_000.0,
            p95: 30_000.0,
        },
        lower_time: PredictedPathQuantiles {
            p50: 11_000.0,
            p80: 21_000.0,
            p95: 31_000.0,
        },
        upper_touch: PredictedTouchCurve {
            barriers_bps: vec![5.0, 10.0],
            probabilities: vec![0.7, 0.3],
        },
        lower_touch: PredictedTouchCurve {
            barriers_bps: vec![5.0, 10.0],
            probabilities: vec![0.6, 0.2],
        },
        first_upper_probability: 0.4,
        first_lower_probability: 0.35,
        neither_probability: 0.25,
        actionable: false,
    };
    let offsets = ExcursionQuantileOffsets {
        upper: [-5.0, 2.0, -3.0],
        lower: [1.0, -5.0, 3.0],
    };

    let calibrated = apply_excursion_calibration(&prediction, &offsets).unwrap();

    assert_eq!(calibrated.upper_excursion.p50, 0.0);
    assert_eq!(calibrated.upper_excursion.p80, 6.0);
    assert_eq!(calibrated.upper_excursion.p95, 6.0);
    assert_eq!(calibrated.lower_excursion.p50, 3.0);
    assert_eq!(calibrated.lower_excursion.p80, 3.0);
    assert_eq!(calibrated.lower_excursion.p95, 7.0);
    let mut expected_unchanged = prediction.clone();
    expected_unchanged.upper_excursion = calibrated.upper_excursion.clone();
    expected_unchanged.lower_excursion = calibrated.lower_excursion.clone();
    assert_eq!(calibrated, expected_unchanged);
}

#[test]
fn calibration_primitives_keep_trailing_calibration_isolated() {
    let training_windows = (0..20)
        .map(|index| format!("window-{index:02}"))
        .collect::<BTreeSet<_>>();
    let outer = PathRiskStructuralFold {
        fold_index: 0,
        training_windows,
        embargoed_windows: ["window-20".to_string()].into_iter().collect(),
        validation_windows: (21..26).map(|index| format!("window-{index:02}")).collect(),
        training_through_ms: 20,
        validation_from_ms: 22,
        validation_through_ms: 26,
    };

    let slice = plan_path_shape_calibration_slice(&outer, 0.20, 4, 1).unwrap();

    assert_eq!(slice.base_training_windows.len(), 15);
    assert_eq!(slice.calibration_embargo_windows.len(), 1);
    assert_eq!(slice.calibration_windows.len(), 4);
    assert_eq!(slice.outer_validation_windows, outer.validation_windows);
    let roles = [
        &slice.base_training_windows,
        &slice.calibration_embargo_windows,
        &slice.calibration_windows,
        &slice.outer_validation_windows,
    ];
    assert!(roles.iter().enumerate().all(|(index, windows)| {
        roles[index + 1..]
            .iter()
            .all(|other| windows.is_disjoint(other))
    }));
    assert!(
        slice.base_training_windows.iter().max() < slice.calibration_embargo_windows.iter().min()
    );
    assert!(
        slice.calibration_embargo_windows.iter().max() < slice.calibration_windows.iter().min()
    );
}

#[test]
fn calibration_primitives_fit_exact_residual_quantiles() {
    let samples = (1..=5)
        .map(|actual| ExcursionCalibrationSample {
            actual_upper_bps: actual as f64,
            actual_lower_bps: actual as f64 + 1.0,
            predicted_upper_bps: [1.0, 2.0, 3.0],
            predicted_lower_bps: [2.0, 3.0, 4.0],
        })
        .collect::<Vec<_>>();

    let offsets = fit_excursion_calibration_offsets(&samples).unwrap();

    assert_eq!(offsets.upper[0], 2.0);
    assert!((offsets.upper[1] - 2.2).abs() < 1e-12);
    assert!((offsets.upper[2] - 1.8).abs() < 1e-12);
    assert_eq!(offsets.lower[0], 2.0);
    assert!((offsets.lower[1] - 2.2).abs() < 1e-12);
    assert!((offsets.lower[2] - 1.8).abs() < 1e-12);
}

#[test]
fn calibrated_prediction_uses_only_declared_outer_fold_roles() {
    let dataset = synthetic_dataset(50);
    let config = PathShapeCalibrationConfig {
        min_training_windows: 24,
        requested_folds: 3,
        outer_embargo_windows: 1,
        calibration_fraction: 0.20,
        min_calibration_windows: 4,
        calibration_embargo_windows: 1,
        l2: 0.1,
        optimization_iterations: 20,
        learning_rate: 0.08,
    };

    let reports = evaluate_path_shape_calibration_folds(&dataset, &config).unwrap();

    assert_eq!(reports.len(), 3);
    for report in &reports {
        assert_eq!(
            report.slice.outer_validation_windows,
            report.fold.validation_windows
        );
        let roles = [
            &report.slice.base_training_windows,
            &report.slice.calibration_embargo_windows,
            &report.slice.calibration_windows,
            &report.fold.embargoed_windows,
            &report.slice.outer_validation_windows,
        ];
        assert!(roles.iter().enumerate().all(|(index, windows)| {
            roles[index + 1..]
                .iter()
                .all(|other| windows.is_disjoint(other))
        }));
        assert_eq!(report.phase_reports.len(), 2);
        assert!(report.phase_reports.iter().all(|phase| {
            phase.base_training_rows == report.slice.base_training_windows.len()
                && phase.calibration_rows == report.slice.calibration_windows.len()
                && phase.holdout_rows == report.slice.outer_validation_windows.len()
                && phase.evaluation_windows == report.slice.outer_validation_windows
                && phase.raw_pinball_loss.is_finite()
                && phase.calibrated_pinball_loss.is_finite()
                && phase.baseline_pinball_loss.is_finite()
                && phase.raw_coverage_error.is_finite()
                && phase.calibrated_coverage_error.is_finite()
        }));
        assert!(report.raw_aggregate_pinball_loss.is_finite());
        assert!(report.calibrated_aggregate_pinball_loss.is_finite());
        assert!(report.aggregate_baseline_pinball_loss.is_finite());
    }
}

fn synthetic_dataset(windows: usize) -> PathRiskDataset {
    let feature_names = PATH_RISK_FEATURE_NAMES
        .iter()
        .map(|name| (*name).to_string())
        .collect::<Vec<_>>();
    let mut rows = Vec::new();
    for index in 0..windows {
        let window_start_ms = 1_700_000_000_000 + index as i64 * 600_000;
        for phase in PathRiskPhase::ALL {
            rows.push(PathRiskDatasetRow {
                window_id: format!("window-{index:04}"),
                phase,
                window_start_ms,
                observation_time_ms: window_start_ms + phase.elapsed_ms(),
                observation_id: format!("observation-{index:04}-{phase:?}"),
                target_settlement_ms: window_start_ms + 600_000,
                observation_price: 60_000.0,
                feature_names: feature_names.clone(),
                feature_values: (0..feature_names.len())
                    .map(|feature| Some(index as f64 * 0.1 + feature as f64))
                    .collect(),
                max_up_bps: 4.0 + index as f64 * 0.05,
                max_down_bps: 3.0 + index as f64 * 0.04,
                max_up_offset_ms: 120_000,
                max_down_offset_ms: 180_000,
                path_points: vec![PathRiskPathPoint {
                    offset_ms: 60_000,
                    return_bps: 1.0,
                }],
                actionable: false,
            });
        }
    }
    PathRiskDataset {
        manifest: PathRiskDatasetManifest {
            schema_version: PATH_RISK_DATASET_SCHEMA_VERSION.to_string(),
            feature_names,
            max_markout_lag_ms: 5_000,
            max_snapshot_age_ms: 2_000,
            max_anchor_delay_ms: 10_000,
            max_path_gap_ms: 15_000,
            input_markout_rows: windows,
            input_microstructure_rows: windows * 10,
            independent_windows: windows,
            eligible_windows: windows,
            dataset_cutoff_ms: Some(1_700_000_000_000 + windows as i64 * 600_000),
            rejection_counts: BTreeMap::new(),
            markout_source: synthetic_source("markouts", windows),
            microstructure_source: synthetic_source("microstructure", windows * 10),
            actionable: false,
        },
        rows,
    }
}

fn synthetic_source(name: &str, rows: usize) -> PathRiskSourceProvenance {
    PathRiskSourceProvenance {
        path: name.into(),
        sha256: format!("sha256:{name}"),
        rows,
        first_time_ms: Some(1),
        last_time_ms: Some(2),
    }
}
