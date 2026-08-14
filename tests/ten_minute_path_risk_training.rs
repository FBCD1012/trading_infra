use std::collections::{BTreeMap, BTreeSet};

use trading_system::research::ten_minute_path_risk::{
    PATH_RISK_DATASET_SCHEMA_VERSION, PathRiskDataset, PathRiskDatasetManifest, PathRiskDatasetRow,
    PathRiskPathPoint, PathRiskPhase, PathRiskSourceProvenance, PathRiskTrainingConfig,
    chronological_window_split, pinball_loss, predict_path_distribution, train_path_risk_model,
    validate_path_risk_model,
};

#[test]
fn chronological_split_keeps_both_phases_of_each_window_together() {
    let dataset = synthetic_dataset(16);
    let split = chronological_window_split(&dataset.rows, 8, 3, 1).expect("split windows");

    assert!(split.training_windows.is_disjoint(&split.selection_windows));
    assert!(split.training_windows.is_disjoint(&split.holdout_windows));
    assert!(split.selection_windows.is_disjoint(&split.holdout_windows));
    assert!(split.training_through_ms < split.selection_from_ms);
    assert!(split.selection_through_ms < split.holdout_from_ms);

    for window in dataset
        .rows
        .iter()
        .map(|row| row.window_id.as_str())
        .collect::<BTreeSet<_>>()
    {
        let memberships = [
            split.training_windows.contains(window),
            split.selection_windows.contains(window),
            split.holdout_windows.contains(window),
            split.embargoed_windows.contains(window),
        ];
        assert_eq!(memberships.into_iter().filter(|value| *value).count(), 1);
    }
}

#[test]
fn trainer_fits_two_non_actionable_phase_models_deterministically() {
    let dataset = synthetic_dataset(40);
    let config = PathRiskTrainingConfig {
        min_windows_per_phase: 16,
        optimization_iterations: 300,
        ..PathRiskTrainingConfig::default()
    };

    let first = train_path_risk_model(&dataset, &config).expect("train first model");
    let second = train_path_risk_model(&dataset, &config).expect("train second model");

    assert_eq!(first, second);
    assert_eq!(first.model.phase_models.len(), 2);
    assert!(!first.model.actionable);
    validate_path_risk_model(&first.model).expect("validate trained model");
    assert_eq!(first.report.phase_reports.len(), 2);
    assert!(
        first
            .report
            .phase_reports
            .iter()
            .all(|report| report.training_windows >= 16 && report.holdout_windows > 0)
    );

    let row = dataset
        .rows
        .iter()
        .find(|row| row.phase == PathRiskPhase::Seconds120)
        .unwrap();
    let prediction =
        predict_path_distribution(&first.model, PathRiskPhase::Seconds120, &row.feature_values)
            .expect("predict trained path model");
    assert!(prediction.upper_excursion.p95 >= prediction.upper_excursion.p50);
    assert!(prediction.lower_excursion.p95 >= prediction.lower_excursion.p50);
    assert!(!prediction.actionable);
}

#[test]
fn pinball_loss_matches_hand_calculation() {
    let actual = [0.0, 10.0];
    let predicted = [2.0, 8.0];
    let loss = pinball_loss(&actual, &predicted, 0.8).expect("pinball loss");
    assert!((loss - 1.0).abs() < 1e-12);
    assert!(pinball_loss(&actual, &[1.0], 0.8).is_err());
    assert!(pinball_loss(&actual, &predicted, 1.2).is_err());
}

fn synthetic_dataset(windows: usize) -> PathRiskDataset {
    let start = 1_800_200_000_000_i64;
    let feature_names = vec!["return_60s".to_string(), "flow_decay".to_string()];
    let mut rows = Vec::new();
    for index in 0..windows {
        let window_start_ms = start + index as i64 * 600_000;
        let feature = index as f64 / windows as f64 * 2.0 - 1.0;
        for phase in [PathRiskPhase::Seconds120, PathRiskPhase::Seconds180] {
            let phase_scale = if phase == PathRiskPhase::Seconds120 {
                1.0
            } else {
                0.75
            };
            let upper = (7.0 + 4.0 * feature) * phase_scale;
            let lower = (6.0 - 3.0 * feature) * phase_scale;
            let horizon_ms = if phase == PathRiskPhase::Seconds120 {
                480_000
            } else {
                420_000
            };
            let material = 4.0;
            rows.push(PathRiskDatasetRow {
                window_id: format!("window-{index:03}"),
                phase,
                window_start_ms,
                observation_time_ms: window_start_ms + phase.elapsed_ms(),
                observation_id: format!("window-{index:03}-{phase:?}"),
                target_settlement_ms: window_start_ms + 600_000,
                observation_price: 100.0,
                feature_names: feature_names.clone(),
                feature_values: vec![Some(feature), Some(feature * 0.5)],
                max_up_bps: upper,
                max_down_bps: lower,
                max_up_offset_ms: horizon_ms / 3,
                max_down_offset_ms: horizon_ms * 2 / 3,
                path_points: vec![
                    PathRiskPathPoint {
                        offset_ms: 0,
                        return_bps: 0.0,
                    },
                    PathRiskPathPoint {
                        offset_ms: horizon_ms / 3,
                        return_bps: upper.max(material),
                    },
                    PathRiskPathPoint {
                        offset_ms: horizon_ms * 2 / 3,
                        return_bps: -lower.max(material),
                    },
                    PathRiskPathPoint {
                        offset_ms: horizon_ms,
                        return_bps: feature,
                    },
                ],
                actionable: false,
            });
        }
    }
    PathRiskDataset {
        manifest: PathRiskDatasetManifest {
            schema_version: PATH_RISK_DATASET_SCHEMA_VERSION.into(),
            feature_names,
            max_markout_lag_ms: 5_000,
            max_snapshot_age_ms: 2_000,
            max_anchor_delay_ms: 10_000,
            max_path_gap_ms: 15_000,
            input_markout_rows: windows,
            input_microstructure_rows: windows * 100,
            independent_windows: windows,
            eligible_windows: windows,
            dataset_cutoff_ms: Some(start + windows as i64 * 600_000),
            rejection_counts: BTreeMap::new(),
            markout_source: source("markouts", windows),
            microstructure_source: source("microstructure", windows * 100),
            actionable: false,
        },
        rows,
    }
}

fn source(name: &str, rows: usize) -> PathRiskSourceProvenance {
    PathRiskSourceProvenance {
        path: name.into(),
        sha256: format!("sha256:{name}"),
        rows,
        first_time_ms: Some(1),
        last_time_ms: Some(2),
    }
}
