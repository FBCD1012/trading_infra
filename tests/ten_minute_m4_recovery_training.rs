use std::fs;

use trading_system::research::{
    ten_minute_m2::M2Phase,
    ten_minute_m4::{
        M4ProbabilityMetrics, M4RecoveredFeatures, M4RecoveryInputRow, M4RecoveryMethod,
        M4RecoveryQuality, M4RecoveryTrainingConfig, M4TrainingConfig, build_recovery_ledger,
        load_m4_recovery_training_comparison, m4_recovery_comparison_blockers,
        persist_m4_recovery_training_comparison, train_m4_recovery_comparison,
    },
};

#[test]
fn matched_recovery_training_uses_one_exact_holdout_and_development_only_weight_selection() {
    let ledger = synthetic_ledger();
    let config = config();
    let original = train_m4_recovery_comparison(&ledger, &config).unwrap();

    assert_eq!(original.holdout_event_ids.len(), 8);
    assert_eq!(
        original.exact_training.holdout_event_ids,
        original.holdout_event_ids
    );
    assert_eq!(
        original.blended_training.holdout_event_ids,
        original.holdout_event_ids
    );
    assert!(
        original.blended_training.development_event_ids.len()
            > original.exact_training.development_event_ids.len()
    );
    assert_eq!(
        original.exact_holdout.overall.independent_events,
        original.blended_holdout.overall.independent_events
    );
    assert!(
        original
            .blended_oof_by_quality
            .contains_key("reconstructed")
    );
    assert!(!original.candidate_created);
    assert!(!original.actionable);

    let output = std::env::temp_dir().join(format!(
        "m4-recovery-training-report-{}",
        chrono::Utc::now().timestamp_nanos_opt().unwrap_or_default()
    ));
    fs::create_dir_all(&output).unwrap();
    persist_m4_recovery_training_comparison(&output, &original).unwrap();
    assert_eq!(
        load_m4_recovery_training_comparison(&output).unwrap(),
        original
    );
    assert!(persist_m4_recovery_training_comparison(&output, &original).is_err());
    fs::remove_dir_all(output).unwrap();

    let mut mutated = ledger.clone();
    for row in &mut mutated.rows {
        if original.holdout_event_ids.contains(&row.event_cluster_id) {
            row.actual_up = !row.actual_up;
        }
    }
    let rerun = train_m4_recovery_comparison(&mutated, &config).unwrap();
    assert_eq!(
        original.selected_reconstruction_weight,
        rerun.selected_reconstruction_weight
    );
    assert_eq!(
        original.blended_training.development_model.coefficients,
        rerun.blended_training.development_model.coefficients
    );
}

#[test]
fn blended_candidate_is_blocked_when_exact_holdout_probability_quality_is_harmed() {
    let exact = metrics(0.20, 0.60, 0.05);
    let blended = metrics(0.22, 0.63, 0.07);
    assert_eq!(
        m4_recovery_comparison_blockers(&exact, &blended),
        vec![
            "blended_exact_holdout_brier_not_better",
            "blended_exact_holdout_log_loss_not_better",
            "blended_exact_holdout_ece_worse",
        ]
    );
}

fn config() -> M4RecoveryTrainingConfig {
    M4RecoveryTrainingConfig {
        training: M4TrainingConfig {
            holdout_events: 8,
            initial_training_events: 8,
            fold_events: 4,
            embargo_events: 1,
            ..M4TrainingConfig::default()
        },
        reconstruction_weight_grid: vec![0.25, 0.5, 0.75],
    }
}

fn synthetic_ledger() -> trading_system::research::ten_minute_m4::M4RecoveryLedger {
    let mut inputs = Vec::new();
    for index in 0..12 {
        let start = 1_790_000_000_000 + index * 600_000;
        let actual_up = index % 2 == 0;
        inputs.push(input(
            &format!("recovered-{index:03}"),
            M2Phase::M2,
            start,
            actual_up,
            M4RecoveryQuality::Reconstructed,
        ));
    }
    for index in 0..36 {
        let start = 1_800_000_000_000 + index * 600_000;
        let actual_up = index % 3 != 0;
        for phase in [M2Phase::M2, M2Phase::M3] {
            inputs.push(input(
                &format!("exact-{index:03}"),
                phase,
                start,
                actual_up,
                M4RecoveryQuality::Exact,
            ));
        }
    }
    build_recovery_ledger(&inputs).unwrap()
}

fn input(
    event: &str,
    phase: M2Phase,
    start: i64,
    actual_up: bool,
    quality: M4RecoveryQuality,
) -> M4RecoveryInputRow {
    let sign = if actual_up { 1.0 } else { -1.0 };
    let exact = quality == M4RecoveryQuality::Exact;
    M4RecoveryInputRow {
        event_cluster_id: event.to_string(),
        phase,
        observation_time_ms: start + phase.elapsed_ms(),
        target_settlement_ms: start + 600_000,
        actual_up,
        quality,
        method: if exact {
            M4RecoveryMethod::RawCausalSnapshot
        } else {
            M4RecoveryMethod::FrozenProbabilityInversion
        },
        source_id: if exact { "raw" } else { "future-oos" }.to_string(),
        model_version: (!exact).then(|| "frozen-model".to_string()),
        features: M4RecoveredFeatures {
            z_remaining: Some(sign * (1.0 + (start % 7) as f64 * 0.01)),
            price_change_60s_bps: Some(sign * 0.2),
            distance_to_strike_bps: exact.then_some(sign * 20.0),
            remaining_volatility_bps: exact.then_some(20.0),
        },
        reason: None,
    }
}

fn metrics(brier: f64, log_loss: f64, ece: f64) -> M4ProbabilityMetrics {
    M4ProbabilityMetrics {
        row_count: 20,
        independent_events: 10,
        effective_event_weight: 10.0,
        brier,
        log_loss,
        auc: 0.7,
        ece,
        calibration_intercept: 0.0,
        calibration_slope: 1.0,
        high_confidence_event_weight: 5.0,
        high_confidence_error_rate: Some(0.1),
    }
}
