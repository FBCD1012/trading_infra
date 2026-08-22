use std::collections::BTreeSet;

use trading_research::ten_minute_m2::{
    M2Candidate, M2DatasetRow, M2GateEvidence, M2ModelState, M2Phase, M2TrainingConfig,
    chronological_event_split, m2_probability_metrics, m2_release_blockers, train_m2_candidate,
};

#[test]
fn chronological_split_keeps_events_whole_embargoed_and_label_causal() {
    let rows = synthetic_rows(30, M2Phase::M2);
    let split =
        chronological_event_split(&rows, M2Candidate::M2ZOnly, 15, 6, 2).expect("split events");

    assert_eq!(split.training_events.len(), 15);
    assert_eq!(split.selection_events.len(), 6);
    assert_eq!(split.holdout_events.len(), 5);
    assert_eq!(split.embargoed_events.len(), 4);
    assert!(split.training_events.is_disjoint(&split.selection_events));
    assert!(split.training_events.is_disjoint(&split.holdout_events));
    assert!(split.selection_events.is_disjoint(&split.holdout_events));
    assert!(split.training_through_ms < split.selection_from_ms);
    assert!(split.selection_through_ms < split.holdout_from_ms);

    let all = split
        .training_events
        .iter()
        .chain(&split.selection_events)
        .chain(&split.holdout_events)
        .chain(&split.embargoed_events)
        .collect::<BTreeSet<_>>();
    assert_eq!(all.len(), 30);
}

#[test]
fn probability_metrics_match_the_fixed_half_baseline_by_hand() {
    let predictions = vec![
        (1_000_i64, 0.5, false),
        (2_000_i64, 0.5, true),
        (3_000_i64, 0.5, false),
        (4_000_i64, 0.5, true),
    ];
    let metrics = m2_probability_metrics(&predictions, 0.65).expect("metrics");

    assert_eq!(metrics.events, 4);
    assert!((metrics.brier - 0.25).abs() < 1e-12);
    assert!((metrics.log_loss - std::f64::consts::LN_2).abs() < 1e-12);
    assert!((metrics.auc - 0.5).abs() < 1e-12);
    assert!((metrics.ece - 0.0).abs() < 1e-12);
    assert!((metrics.calibration_intercept - 0.0).abs() < 1e-12);
    assert!((metrics.calibration_slope - 0.0).abs() < 1e-12);
    assert_eq!(metrics.high_confidence_events, 0);
    assert_eq!(metrics.high_confidence_error_rate, None);
}

#[test]
fn expanding_walk_forward_is_strictly_prior_and_seed_deterministic() {
    let rows = synthetic_rows(180, M2Phase::M2);
    let config = M2TrainingConfig {
        min_events: 80,
        initial_walk_forward_events: 80,
        walk_forward_fold_events: 20,
        embargo_events: 1,
        bootstrap_samples: 200,
        bootstrap_block_events: 10,
        seed: 42,
        l2_grid: vec![0.003, 0.01, 0.03, 0.1],
        ..M2TrainingConfig::default()
    };

    let first = train_m2_candidate(&rows, M2Candidate::M2ZOnly, "protocol-v1", &config)
        .expect("train candidate");
    let second = train_m2_candidate(&rows, M2Candidate::M2ZOnly, "protocol-v1", &config)
        .expect("train candidate again");

    assert_eq!(first.report, second.report);
    assert_eq!(first.model.model_version, second.model.model_version);
    assert_eq!(
        first.model.coefficients,
        vec![-0.19099511437536054, 4.1586370279773135]
    );
    assert!(
        first
            .report
            .walk_forward_folds
            .iter()
            .all(|fold| fold.training_through_ms < fold.validation_from_ms)
    );
    assert_eq!(first.report.walk_forward_metrics.events, 100);
    assert!(first.report.walk_forward_metrics.auc > 0.70);
    assert!(!first.model.actionable);
    assert!(matches!(
        first.model.state,
        M2ModelState::CollectingOos | M2ModelState::ResearchRejected
    ));
    assert!(
        first
            .model
            .blockers
            .iter()
            .any(|blocker| blocker == "historical_discovery_not_sealed_oos")
    );
}

#[test]
fn release_gate_names_every_failed_probability_quality_requirement() {
    let evidence = M2GateEvidence {
        independent_events: 999,
        brier: 0.251,
        log_loss: 0.70,
        brier_improvement_ci95: (-0.01, 0.02),
        calibration_intercept: 0.2,
        calibration_slope: 0.7,
        high_confidence_events: 20,
        high_confidence_error_rate: Some(0.30),
        sessions: vec!["us".to_string()],
        volatility_regimes: vec!["low".to_string()],
        sealed_future_oos: false,
    };
    let blockers = m2_release_blockers(&evidence);

    for expected in [
        "insufficient_independent_events",
        "brier_not_better_than_half",
        "log_loss_not_better_than_half",
        "brier_improvement_interval_crosses_zero",
        "calibration_intercept_out_of_range",
        "calibration_slope_out_of_range",
        "high_confidence_error_rate_too_high",
        "insufficient_session_coverage",
        "insufficient_volatility_regime_coverage",
        "historical_discovery_not_sealed_oos",
    ] {
        assert!(
            blockers.iter().any(|blocker| blocker == expected),
            "missing {expected}"
        );
    }
}

#[test]
fn frozen_training_cutoff_includes_labels_not_only_observations() {
    let rows = synthetic_rows(3, M2Phase::M2);
    let cutoff_before_labels = rows
        .iter()
        .map(|row| row.observation_time_ms)
        .max()
        .unwrap();
    let result = trading_research::ten_minute_m2::freeze_m2_model(
        M2Candidate::M2ZOnly,
        "protocol-v1",
        cutoff_before_labels,
        &rows,
        vec![0.0, 1.0],
        0.01,
    );
    assert!(result.is_err());
}

fn synthetic_rows(events: usize, phase: M2Phase) -> Vec<M2DatasetRow> {
    (0..events)
        .map(|index| {
            let window_start_ms = 1_800_000_000_000_i64 + index as i64 * 600_000;
            let observation_offset = if phase == M2Phase::M2 {
                120_000
            } else {
                180_000
            };
            let z = (index as f64 % 11.0 - 5.0) / 2.0;
            M2DatasetRow {
                event_cluster_id: format!("event-{index:04}"),
                phase,
                window_start_ms,
                observation_time_ms: window_start_ms + observation_offset,
                observation_id: format!("observation-{index:04}"),
                target_settlement_ms: window_start_ms + 600_000,
                strike_price: 100.0,
                current_price: 100.0 + z / 100.0,
                distance_to_strike_bps: z,
                m0_remaining_volatility_bps: 10.0,
                remaining_secs: if phase == M2Phase::M2 { 480 } else { 420 },
                z_remaining: z,
                price_change_60s_bps: Some(z * 0.2),
                actual_up: z + ((index % 5) as f64 - 2.0) * 0.35 > 0.0,
            }
        })
        .collect()
}
