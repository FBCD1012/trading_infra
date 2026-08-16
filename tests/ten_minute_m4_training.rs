use std::collections::BTreeSet;

use trading_system::research::{
    ten_minute_m2::{M2DatasetRow, M2Phase},
    ten_minute_m4::{
        M4Dataset, M4ScoredRow, M4TrainingConfig, build_m4_dataset_from_m2_rows,
        m4_probability_diagnostics, train_m4_development,
    },
};

#[test]
fn chronological_split_seals_latest_120_whole_events_with_causal_folds() {
    let dataset = dataset(360, false);
    let result = train_m4_development(&dataset, &training_config()).unwrap();

    assert_eq!(result.development_event_ids.len(), 240);
    assert_eq!(result.holdout_event_ids.len(), 120);
    assert_eq!(result.holdout_event_ids.first().unwrap(), "event-240");
    assert_eq!(result.holdout_event_ids.last().unwrap(), "event-359");
    assert!(
        result
            .development_event_ids
            .iter()
            .all(|id| !result.holdout_event_ids.contains(id))
    );
    for fold in &result.folds {
        assert!(fold.training_through_ms < fold.validation_from_ms);
        assert!(
            fold.training_event_ids
                .iter()
                .all(|id| !fold.validation_event_ids.contains(id))
        );
        assert!(
            fold.validation_event_ids
                .iter()
                .all(|id| !result.holdout_event_ids.contains(id))
        );
    }

    let holdout = result
        .holdout_event_ids
        .iter()
        .cloned()
        .collect::<BTreeSet<_>>();
    assert!(
        dataset
            .rows
            .iter()
            .filter(|row| holdout.contains(&row.event_cluster_id))
            .all(|row| row.target_settlement_ms > result.development_model.training_cutoff_ms)
    );
}

#[test]
fn holdout_labels_cannot_change_selection_preprocessing_or_model_identity() {
    let original = train_m4_development(&dataset(360, false), &training_config()).unwrap();
    let mutated = train_m4_development(&dataset(360, true), &training_config()).unwrap();

    assert_eq!(original.selected_l2, mutated.selected_l2);
    assert_eq!(
        original.development_model.feature_means,
        mutated.development_model.feature_means
    );
    assert_eq!(
        original.development_model.feature_scales,
        mutated.development_model.feature_scales
    );
    assert_eq!(
        original.development_model.coefficients,
        mutated.development_model.coefficients
    );
    assert_eq!(
        original.development_model.artifact_sha256,
        mutated.development_model.artifact_sha256
    );
    assert_eq!(
        original.development_dataset_sha256,
        mutated.development_dataset_sha256
    );
}

#[test]
fn weighted_metrics_and_phase_slices_match_hand_calculation() {
    let scored = vec![
        scored("a", M2Phase::M2, 0.1, false, 0.5),
        scored("a", M2Phase::M3, 0.9, true, 0.5),
        scored("b", M2Phase::M2, 0.4, true, 1.0),
        scored("c", M2Phase::M3, 0.6, false, 1.0),
    ];
    let diagnostics = m4_probability_diagnostics(&scored, 0.70).unwrap();
    let expected_brier = (0.5 * 0.01 + 0.5 * 0.01 + 0.36 + 0.36) / 3.0;
    let expected_log_loss =
        (0.5 * -0.9_f64.ln() + 0.5 * -0.9_f64.ln() - 0.4_f64.ln() - 0.4_f64.ln()) / 3.0;
    assert!((diagnostics.overall.brier - expected_brier).abs() < 1e-12);
    assert!((diagnostics.overall.log_loss - expected_log_loss).abs() < 1e-12);
    assert!((diagnostics.overall.auc - (1.25 / 2.25)).abs() < 1e-12);
    assert_eq!(diagnostics.overall.row_count, 4);
    assert_eq!(diagnostics.overall.independent_events, 3);
    assert!((diagnostics.overall.effective_event_weight - 3.0).abs() < 1e-12);
    assert!((diagnostics.overall.high_confidence_event_weight - 1.0).abs() < 1e-12);
    assert_eq!(diagnostics.overall.high_confidence_error_rate, Some(0.0));
    assert_eq!(diagnostics.reliability_bins.len(), 10);
    assert!(
        (diagnostics
            .reliability_bins
            .iter()
            .map(|bin| bin.event_weight)
            .sum::<f64>()
            - 3.0)
            .abs()
            < 1e-12
    );
    assert_eq!(diagnostics.m2.as_ref().unwrap().row_count, 2);
    assert_eq!(diagnostics.m3.as_ref().unwrap().row_count, 2);
    assert!(diagnostics.overall.calibration_intercept.is_finite());
    assert!(diagnostics.overall.calibration_slope.is_finite());
}

fn training_config() -> M4TrainingConfig {
    M4TrainingConfig {
        holdout_events: 120,
        initial_training_events: 80,
        fold_events: 40,
        embargo_events: 1,
        l2_grid: vec![0.001, 0.003, 0.01, 0.03, 0.1, 0.3],
        ..M4TrainingConfig::default()
    }
}

fn dataset(events: usize, mutate_holdout: bool) -> M4Dataset {
    let mut rows = Vec::new();
    for index in 0..events {
        let mut actual_up = index % 3 != 0;
        if mutate_holdout && index >= events - 120 {
            actual_up = !actual_up;
        }
        let sign = if actual_up { 1.0 } else { -1.0 };
        let start = 1_800_000_000_000 + index as i64 * 600_000;
        let volatility = match index % 3 {
            0 => 10.0,
            1 => 20.0,
            _ => 35.0,
        };
        rows.push(m2_row(
            index,
            M2Phase::M2,
            start,
            0.8 * sign + (index % 7) as f64 * 0.03,
            0.2 * sign,
            volatility,
            actual_up,
        ));
        rows.push(m2_row(
            index,
            M2Phase::M3,
            start,
            1.2 * sign - (index % 5) as f64 * 0.02,
            -0.1 * sign,
            volatility,
            actual_up,
        ));
    }
    build_m4_dataset_from_m2_rows(&rows, super_provenance()).unwrap()
}

fn m2_row(
    index: usize,
    phase: M2Phase,
    start: i64,
    z: f64,
    momentum: f64,
    volatility: f64,
    actual_up: bool,
) -> M2DatasetRow {
    let target = start + 600_000;
    M2DatasetRow {
        event_cluster_id: format!("event-{index:03}"),
        phase,
        window_start_ms: start,
        observation_time_ms: start + phase.elapsed_ms(),
        observation_id: format!("event-{index:03}-{phase:?}"),
        target_settlement_ms: target,
        strike_price: 100.0,
        current_price: 100.0 + z / 100.0,
        distance_to_strike_bps: z * volatility,
        m0_remaining_volatility_bps: volatility,
        remaining_secs: phase.remaining_secs(),
        z_remaining: z,
        price_change_60s_bps: Some(momentum),
        actual_up,
    }
}

fn super_provenance() -> trading_system::research::ten_minute_m4::M4SourceProvenance {
    use std::path::PathBuf;
    use trading_system::research::ten_minute_m4::{M4SourceFile, M4SourceProvenance};
    M4SourceProvenance {
        source_m2_schema_version: "ten-minute-m2-dataset.v2".to_string(),
        max_markout_lag_ms: 5_000,
        max_snapshot_age_ms: 2_000,
        max_m0_anchor_delay_ms: 10_000,
        markouts: M4SourceFile {
            original_path: PathBuf::from("markouts.csv"),
            snapshot_path: PathBuf::from("m4_source_snapshot/markouts.csv"),
            sha256: "sha256:markouts".to_string(),
            bytes: 1,
        },
        microstructure: M4SourceFile {
            original_path: PathBuf::from("microstructure.csv"),
            snapshot_path: PathBuf::from("m4_source_snapshot/microstructure.csv"),
            sha256: "sha256:microstructure".to_string(),
            bytes: 1,
        },
    }
}

fn scored(
    event: &str,
    phase: M2Phase,
    probability: f64,
    actual_up: bool,
    event_weight: f64,
) -> M4ScoredRow {
    M4ScoredRow {
        event_cluster_id: event.to_string(),
        phase,
        observation_time_ms: 1,
        target_settlement_ms: 2,
        up_probability: probability,
        actual_up,
        event_weight,
        session: "us".to_string(),
        volatility_regime: "low".to_string(),
    }
}
