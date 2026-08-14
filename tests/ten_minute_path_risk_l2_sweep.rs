use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    sync::atomic::{AtomicU64, Ordering},
};

use trading_system::research::ten_minute_path_risk::{
    PATH_RISK_DATASET_SCHEMA_VERSION, PathRiskDataset, PathRiskDatasetManifest, PathRiskDatasetRow,
    PathRiskPathPoint, PathRiskPhase, PathRiskSourceProvenance, PathRiskTrainingConfig,
    persist_path_risk_l2_sweep_atomic, train_path_risk_l2_sweep,
};

static NEXT_ROOT: AtomicU64 = AtomicU64::new(0);

#[test]
fn sweep_trains_deterministic_fixed_l2_candidates_on_one_split() {
    let dataset = synthetic_dataset(40);
    let l2_values = [0.1, 0.3, 1.0, 3.0];
    let config = PathRiskTrainingConfig {
        min_windows_per_phase: 16,
        optimization_iterations: 120,
        ..PathRiskTrainingConfig::default()
    };

    let first = train_path_risk_l2_sweep(&dataset, &l2_values, &config).unwrap();
    let second = train_path_risk_l2_sweep(&dataset, &l2_values, &config).unwrap();

    assert_eq!(first, second);
    assert_eq!(first.l2_values, l2_values);
    assert_eq!(first.candidates.len(), 4);
    assert!(!first.actionable);
    let ids = first
        .candidates
        .iter()
        .map(|candidate| candidate.candidate_id.as_str())
        .collect::<BTreeSet<_>>();
    assert_eq!(ids.len(), 4);
    for (candidate, expected_l2) in first.candidates.iter().zip(l2_values) {
        assert_eq!(candidate.l2, expected_l2);
        assert!(!candidate.actionable);
        assert_eq!(
            candidate.output.model.training_cutoff_ms,
            first.dataset_cutoff_ms
        );
        assert_eq!(
            candidate.output.model.source_identity_sha256,
            first.source_identity_sha256
        );
        assert!(
            candidate
                .output
                .report
                .phase_reports
                .iter()
                .all(|phase| phase.selected_l2 == expected_l2)
        );
    }
    let split_counts = first
        .candidates
        .iter()
        .map(|candidate| {
            candidate
                .output
                .report
                .phase_reports
                .iter()
                .map(|phase| {
                    (
                        phase.phase,
                        phase.training_windows,
                        phase.selection_windows,
                        phase.holdout_windows,
                    )
                })
                .collect::<Vec<_>>()
        })
        .collect::<Vec<_>>();
    assert!(split_counts.windows(2).all(|pair| pair[0] == pair[1]));
}

#[test]
fn sweep_rejects_invalid_or_duplicate_l2_values() {
    let dataset = synthetic_dataset(40);
    let config = PathRiskTrainingConfig {
        min_windows_per_phase: 16,
        optimization_iterations: 10,
        ..PathRiskTrainingConfig::default()
    };

    for invalid in [
        vec![],
        vec![0.0],
        vec![-0.1],
        vec![f64::NAN],
        vec![0.3, 0.3],
    ] {
        assert!(train_path_risk_l2_sweep(&dataset, &invalid, &config).is_err());
    }
}

#[test]
fn pairwise_metrics_use_identical_holdout_rows_and_detect_identical_predictions() {
    let dataset = synthetic_dataset(40);
    let output = train_path_risk_l2_sweep(
        &dataset,
        &[0.1, 0.3],
        &PathRiskTrainingConfig {
            min_windows_per_phase: 16,
            optimization_iterations: 0,
            ..PathRiskTrainingConfig::default()
        },
    )
    .unwrap();

    assert_eq!(output.pairwise_differences.len(), 2);
    assert!(output.pairwise_differences.iter().all(|comparison| {
        comparison.holdout_rows > 0
            && comparison.mean_absolute_excursion_quantile_difference_bps == 0.0
            && !comparison.actionable
    }));
    assert_eq!(
        output.pairwise_differences[0].left_candidate_id,
        output.pairwise_differences[1].left_candidate_id
    );
    assert_eq!(
        output.pairwise_differences[0].right_candidate_id,
        output.pairwise_differences[1].right_candidate_id
    );
    assert_ne!(
        output.pairwise_differences[0].phase,
        output.pairwise_differences[1].phase
    );
}

#[test]
fn sweep_persistence_is_immutable_and_keeps_candidate_artifacts_separate() {
    let dataset = synthetic_dataset(40);
    let output = train_path_risk_l2_sweep(
        &dataset,
        &[0.1, 0.3],
        &PathRiskTrainingConfig {
            min_windows_per_phase: 16,
            optimization_iterations: 10,
            ..PathRiskTrainingConfig::default()
        },
    )
    .unwrap();
    let root = std::env::temp_dir().join(format!(
        "path-risk-l2-sweep-{}-{}",
        std::process::id(),
        NEXT_ROOT.fetch_add(1, Ordering::Relaxed)
    ));

    persist_path_risk_l2_sweep_atomic(&root, &dataset.manifest, &output).unwrap();
    assert!(root.join("l2_0_1/path_risk_v1.json").is_file());
    assert!(root.join("l2_0_3/path_risk_v1.json").is_file());
    assert!(root.join("dataset_manifest_v1.json").is_file());
    assert!(root.join("l2_sweep_report_v1.json").is_file());
    assert!(persist_path_risk_l2_sweep_atomic(&root, &dataset.manifest, &output).is_err());

    fs::remove_dir_all(root).unwrap();
}

fn synthetic_dataset(windows: usize) -> PathRiskDataset {
    let start = 1_800_200_000_000_i64;
    let feature_names = vec!["return_60s".to_string(), "flow_decay".to_string()];
    let mut rows = Vec::new();
    for index in 0..windows {
        let window_start_ms = start + index as i64 * 600_000;
        let feature = index as f64 / windows as f64 * 2.0 - 1.0;
        for phase in PathRiskPhase::ALL {
            let phase_scale = if phase == PathRiskPhase::Seconds120 {
                1.0
            } else {
                0.75
            };
            let upper = (7.0 + 4.0 * feature) * phase_scale;
            let lower = (6.0 - 3.0 * feature) * phase_scale;
            let horizon_ms = 600_000 - phase.elapsed_ms();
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
                        return_bps: upper,
                    },
                    PathRiskPathPoint {
                        offset_ms: horizon_ms * 2 / 3,
                        return_bps: -lower,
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
