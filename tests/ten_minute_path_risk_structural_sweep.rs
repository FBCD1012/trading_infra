use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    sync::atomic::{AtomicU64, Ordering},
};

use trading_system::research::ten_minute_path_risk::{
    PATH_RISK_DATASET_SCHEMA_VERSION, PATH_RISK_FEATURE_NAMES, PathRiskDataset,
    PathRiskDatasetManifest, PathRiskDatasetRow, PathRiskFeatureRecipe, PathRiskPathPoint,
    PathRiskPhase, PathRiskSourceProvenance, PathRiskStructuralTrainingConfig, PathRiskVariantKind,
    path_risk_structural_selection_blockers, persist_path_risk_structural_sweep_atomic,
    plan_path_risk_structural_folds, predict_path_risk_structural_candidate,
    train_path_risk_structural_candidate, train_path_risk_structural_sweep,
    transform_path_risk_features,
};

static NEXT_ROOT: AtomicU64 = AtomicU64::new(0);

#[test]
fn feature_recipe_declares_three_distinct_causal_representations() {
    assert_eq!(
        PathRiskVariantKind::Stable
            .transformed_feature_names()
            .len(),
        8
    );
    assert!(
        PathRiskVariantKind::Shape
            .transformed_feature_names()
            .contains(&"abs_price_change_60s_bps".to_string())
    );
    assert!(
        PathRiskVariantKind::Pooled
            .transformed_feature_names()
            .contains(&"phase_seconds180".to_string())
    );
}

#[test]
fn feature_recipe_propagates_missingness_only_to_dependent_terms() {
    let recipe = PathRiskFeatureRecipe::for_kind(PathRiskVariantKind::Shape);
    let raw_names = PATH_RISK_FEATURE_NAMES
        .iter()
        .map(|name| (*name).to_string())
        .collect::<Vec<_>>();
    let mut raw_values = vec![Some(1.0); raw_names.len()];
    let price_60 = raw_names
        .iter()
        .position(|name| name == "price_change_60s_bps")
        .unwrap();
    raw_values[price_60] = None;

    let transformed =
        transform_path_risk_features(&recipe, PathRiskPhase::Seconds120, &raw_names, &raw_values)
            .unwrap();
    let value = |name: &str| {
        transformed[recipe
            .transformed_feature_names
            .iter()
            .position(|candidate| candidate == name)
            .unwrap()]
    };

    assert_eq!(value("price_change_60s_bps"), None);
    assert_eq!(value("abs_price_change_60s_bps"), None);
    assert_eq!(value("momentum_acceleration_10s_60s_bps"), None);
    assert_eq!(value("price_change_10s_bps"), Some(1.0));
    assert_eq!(value("abs_price_change_10s_bps"), Some(1.0));
    assert_eq!(value("cvd_acceleration_10s_60s"), Some(0.0));
}

#[test]
fn chronological_folds_keep_complete_windows_isolated_and_expand_forward() {
    let rows = synthetic_rows(40);
    let folds = plan_path_risk_structural_folds(&rows, 16, 3, 1).unwrap();

    assert_eq!(folds.len(), 3);
    assert!(folds.iter().all(|fold| !fold.validation_windows.is_empty()));
    assert!(folds.windows(2).all(|pair| {
        pair[0].training_windows.len() < pair[1].training_windows.len()
            && pair[0].validation_through_ms < pair[1].validation_from_ms
    }));
    for fold in &folds {
        assert!(fold.training_through_ms < fold.validation_from_ms);
        assert!(fold.training_windows.is_disjoint(&fold.embargoed_windows));
        assert!(fold.training_windows.is_disjoint(&fold.validation_windows));
        assert!(fold.embargoed_windows.is_disjoint(&fold.validation_windows));
        for window_id in &fold.validation_windows {
            assert_eq!(
                rows.iter()
                    .filter(|row| &row.window_id == window_id)
                    .map(|row| row.phase)
                    .collect::<std::collections::BTreeSet<_>>(),
                PathRiskPhase::ALL.into_iter().collect()
            );
        }
    }
    let validation_sets = folds
        .iter()
        .map(|fold| fold.validation_windows.clone())
        .collect::<Vec<_>>();
    assert!(validation_sets.iter().enumerate().all(|(index, windows)| {
        validation_sets[index + 1..]
            .iter()
            .all(|other| windows.is_disjoint(other))
    }));
}

#[test]
fn phase_specific_training_compares_stable_and_shape_on_identical_pure_path_folds() {
    let dataset = synthetic_dataset(40);
    let config = PathRiskStructuralTrainingConfig {
        min_training_windows: 16,
        requested_folds: 3,
        embargo_windows: 1,
        l2: 0.1,
        optimization_iterations: 120,
        ..PathRiskStructuralTrainingConfig::default()
    };

    let stable =
        train_path_risk_structural_candidate(&dataset, PathRiskVariantKind::Stable, &config)
            .unwrap();
    let shape = train_path_risk_structural_candidate(&dataset, PathRiskVariantKind::Shape, &config)
        .unwrap();

    for candidate in [&stable, &shape] {
        assert_eq!(candidate.l2, 0.1);
        assert_eq!(candidate.model.phase_models.len(), 2);
        assert_eq!(candidate.fold_reports.len(), 3);
        assert!(!candidate.actionable);
        assert!(candidate.fold_reports.iter().all(|fold| {
            fold.phase_reports.len() == 2
                && fold.phase_reports.iter().all(|phase| {
                    phase.holdout_pinball_loss.is_finite()
                        && phase.baseline_pinball_loss.is_finite()
                        && phase.coverage_error.is_finite()
                        && phase.p50_coverage.is_finite()
                        && phase.p80_coverage.is_finite()
                        && phase.p95_coverage.is_finite()
                })
        }));
        assert!(
            candidate
                .blockers
                .iter()
                .all(|blocker| !blocker.contains("first_side"))
        );
    }
    assert_eq!(
        stable
            .fold_reports
            .iter()
            .map(|fold| fold.fold.clone())
            .collect::<Vec<_>>(),
        shape
            .fold_reports
            .iter()
            .map(|fold| fold.fold.clone())
            .collect::<Vec<_>>()
    );
    assert_eq!(
        stable.model.phase_models[0]
            .upper_excursion
            .p50
            .coefficients
            .len(),
        stable.recipe.transformed_feature_names.len() * 2
    );
}

#[test]
fn pooled_training_shares_one_fit_and_preserves_phase_specific_horizons() {
    let dataset = synthetic_dataset(40);
    let config = PathRiskStructuralTrainingConfig {
        min_training_windows: 16,
        requested_folds: 3,
        embargo_windows: 1,
        l2: 0.1,
        optimization_iterations: 120,
        ..PathRiskStructuralTrainingConfig::default()
    };

    let pooled =
        train_path_risk_structural_candidate(&dataset, PathRiskVariantKind::Pooled, &config)
            .unwrap();

    assert_eq!(pooled.model.phase_models.len(), 2);
    let phase120 = pooled
        .model
        .phase_models
        .iter()
        .find(|model| model.phase == PathRiskPhase::Seconds120)
        .unwrap();
    let phase180 = pooled
        .model
        .phase_models
        .iter()
        .find(|model| model.phase == PathRiskPhase::Seconds180)
        .unwrap();
    assert_eq!(phase120.horizon_ms, 480_000);
    assert_eq!(phase180.horizon_ms, 420_000);
    assert_eq!(phase120.feature_means, phase180.feature_means);
    assert_eq!(phase120.feature_scales, phase180.feature_scales);
    assert_eq!(phase120.upper_excursion, phase180.upper_excursion);
    assert_eq!(phase120.lower_excursion, phase180.lower_excursion);
    assert!(pooled.fold_reports.iter().all(|fold| {
        fold.phase_reports.iter().all(|phase| {
            phase.training_rows == fold.fold.training_windows.len() * PathRiskPhase::ALL.len()
        })
    }));

    let raw = &dataset.rows[0];
    let prediction120 = predict_path_risk_structural_candidate(
        &pooled,
        PathRiskPhase::Seconds120,
        &raw.feature_names,
        &raw.feature_values,
    )
    .unwrap();
    let prediction180 = predict_path_risk_structural_candidate(
        &pooled,
        PathRiskPhase::Seconds180,
        &raw.feature_names,
        &raw.feature_values,
    )
    .unwrap();
    assert_eq!(prediction120.phase, PathRiskPhase::Seconds120);
    assert_eq!(prediction180.phase, PathRiskPhase::Seconds180);
}

#[test]
fn selection_uses_only_path_improvement_fold_consistency_and_coverage() {
    let dataset = synthetic_dataset(40);
    let config = PathRiskStructuralTrainingConfig {
        min_training_windows: 16,
        requested_folds: 3,
        embargo_windows: 1,
        l2: 0.1,
        optimization_iterations: 20,
        min_aggregate_improvement: 0.01,
        max_coverage_error: 0.08,
        ..PathRiskStructuralTrainingConfig::default()
    };
    let mut candidate =
        train_path_risk_structural_candidate(&dataset, PathRiskVariantKind::Stable, &config)
            .unwrap();
    for fold in &mut candidate.fold_reports {
        fold.aggregate_pinball_loss = 0.98;
        fold.aggregate_baseline_pinball_loss = 1.0;
        fold.aggregate_improvement_ratio = 0.02;
        fold.improves_over_baseline = true;
        for phase in &mut fold.phase_reports {
            phase.holdout_pinball_loss = 0.98;
            phase.baseline_pinball_loss = 1.0;
            phase.improvement_ratio = 0.02;
            phase.coverage_error = 0.01;
        }
    }
    assert!(path_risk_structural_selection_blockers(&candidate, &config).is_empty());

    let mut rejected = candidate.clone();
    rejected.fold_reports[0].aggregate_pinball_loss = 1.01;
    rejected.fold_reports[0].aggregate_improvement_ratio = -0.01;
    rejected.fold_reports[0].improves_over_baseline = false;
    rejected.fold_reports[1].aggregate_pinball_loss = 1.01;
    rejected.fold_reports[1].aggregate_improvement_ratio = -0.01;
    rejected.fold_reports[1].improves_over_baseline = false;
    for fold in &mut rejected.fold_reports {
        let phase120 = fold
            .phase_reports
            .iter_mut()
            .find(|phase| phase.phase == PathRiskPhase::Seconds120)
            .unwrap();
        phase120.holdout_pinball_loss = 1.01;
        phase120.baseline_pinball_loss = 1.0;
        phase120.improvement_ratio = -0.01;
    }
    rejected.fold_reports[2].phase_reports[0].coverage_error = 0.20;
    let blockers = path_risk_structural_selection_blockers(&rejected, &config);
    assert!(blockers.contains(&"aggregate_pinball_improvement_below_minimum".to_string()));
    assert!(blockers.contains(&"seconds120_pinball_does_not_beat_baseline".to_string()));
    assert!(blockers.contains(&"fewer_than_two_improving_folds".to_string()));
    assert!(blockers.contains(&"coverage_error_exceeds_tolerance".to_string()));
    assert!(
        blockers
            .iter()
            .all(|blocker| !blocker.contains("first_side"))
    );
}

#[test]
fn selection_sweep_is_deterministic_and_persistence_is_immutable() {
    let dataset = synthetic_dataset(40);
    let config = PathRiskStructuralTrainingConfig {
        min_training_windows: 16,
        requested_folds: 3,
        embargo_windows: 1,
        l2: 0.1,
        optimization_iterations: 20,
        ..PathRiskStructuralTrainingConfig::default()
    };
    let first = train_path_risk_structural_sweep(&dataset, &config).unwrap();
    let second = train_path_risk_structural_sweep(&dataset, &config).unwrap();

    assert_eq!(first, second);
    assert_eq!(first.candidates.len(), 3);
    assert_eq!(
        first
            .candidates
            .iter()
            .map(|candidate| candidate.kind)
            .collect::<BTreeSet<_>>(),
        PathRiskVariantKind::ALL.into_iter().collect()
    );
    assert!(!first.actionable);
    assert!(first.candidates.iter().all(|candidate| {
        !candidate.actionable
            && !candidate.model.actionable
            && candidate
                .blockers
                .iter()
                .all(|blocker| !blocker.contains("first_side"))
    }));

    let root = std::env::temp_dir().join(format!(
        "path-risk-structural-sweep-{}-{}",
        std::process::id(),
        NEXT_ROOT.fetch_add(1, Ordering::Relaxed)
    ));
    persist_path_risk_structural_sweep_atomic(&root, &dataset.manifest, &first).unwrap();
    assert!(
        root.join("path_stable/path_risk_structural_v1.json")
            .is_file()
    );
    assert!(
        root.join("path_shape/path_risk_structural_v1.json")
            .is_file()
    );
    assert!(
        root.join("path_pooled/path_risk_structural_v1.json")
            .is_file()
    );
    assert!(root.join("dataset_manifest_v1.json").is_file());
    assert!(root.join("structural_sweep_report_v1.json").is_file());
    assert!(persist_path_risk_structural_sweep_atomic(&root, &dataset.manifest, &first).is_err());
    fs::remove_dir_all(root).unwrap();
}

fn synthetic_rows(windows: usize) -> Vec<PathRiskDatasetRow> {
    let feature_names = PATH_RISK_FEATURE_NAMES
        .iter()
        .map(|name| (*name).to_string())
        .collect::<Vec<_>>();
    let mut rows = Vec::new();
    for index in 0..windows {
        let window_start_ms = 1_700_000_000_000 + index as i64 * 600_000;
        for phase in PathRiskPhase::ALL {
            let observation_time_ms = window_start_ms + phase.elapsed_ms();
            rows.push(PathRiskDatasetRow {
                window_id: format!("window-{index:04}"),
                phase,
                window_start_ms,
                observation_time_ms,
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
    rows
}

fn synthetic_dataset(windows: usize) -> PathRiskDataset {
    let rows = synthetic_rows(windows);
    let start = rows.first().unwrap().window_start_ms;
    PathRiskDataset {
        manifest: PathRiskDatasetManifest {
            schema_version: PATH_RISK_DATASET_SCHEMA_VERSION.to_string(),
            feature_names: PATH_RISK_FEATURE_NAMES
                .iter()
                .map(|name| (*name).to_string())
                .collect(),
            max_markout_lag_ms: 5_000,
            max_snapshot_age_ms: 2_000,
            max_anchor_delay_ms: 10_000,
            max_path_gap_ms: 15_000,
            input_markout_rows: windows,
            input_microstructure_rows: windows * 10,
            independent_windows: windows,
            eligible_windows: windows,
            dataset_cutoff_ms: Some(start + windows as i64 * 600_000),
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
