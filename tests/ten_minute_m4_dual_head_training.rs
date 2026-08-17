use std::fs;

use trading_system::research::{
    ten_minute_m2::M2Phase,
    ten_minute_m4::{
        M4DualHeadTrainingConfig, M4RecoveredFeatures, M4RecoveryInputRow, M4RecoveryMethod,
        M4RecoveryQuality, M4TrainingConfig, build_recovery_ledger,
        load_m4_dual_head_training_comparison, persist_m4_dual_head_training_outputs,
        train_m4_dual_head_recovery_comparison,
    },
};

#[test]
fn dual_head_comparison_uses_one_exact_holdout_and_trains_recovered_m3() {
    let ledger = synthetic_ledger();
    let comparison = train_m4_dual_head_recovery_comparison(&ledger, &config()).unwrap();

    assert_eq!(comparison.holdout_event_ids.len(), 8);
    assert_eq!(
        comparison.exact_training.holdout_event_ids,
        comparison.holdout_event_ids
    );
    assert_eq!(
        comparison.blended_training.holdout_event_ids,
        comparison.holdout_event_ids
    );
    assert!(comparison.recovered_m3_training_rows >= 12);
    assert!(
        comparison
            .blended_training
            .development_model
            .m3
            .training_rows
            > comparison.exact_training.development_model.m3.training_rows
    );
    assert_eq!(
        comparison.exact_holdout.overall.independent_events,
        comparison.blended_holdout.overall.independent_events
    );
    assert!(!comparison.candidate_created && !comparison.actionable);

    let output = std::env::temp_dir().join(format!(
        "m4-dual-head-output-{}",
        chrono::Utc::now().timestamp_nanos_opt().unwrap_or_default()
    ));
    fs::create_dir_all(&output).unwrap();
    persist_m4_dual_head_training_outputs(&output, &ledger, &comparison).unwrap();
    assert_eq!(
        load_m4_dual_head_training_comparison(&output).unwrap(),
        comparison
    );
    assert!(persist_m4_dual_head_training_outputs(&output, &ledger, &comparison).is_err());
    assert!(output.join("m4_dual_head_exact_dataset_v3.json").is_file());
    assert!(
        output
            .join("m4_dual_head_blended_dataset_v3.json")
            .is_file()
    );
    assert!(output.join("m4_dual_head_exact_model_v3.json").is_file());
    assert!(output.join("m4_dual_head_blended_model_v3.json").is_file());
    fs::remove_dir_all(output).unwrap();
}

#[test]
fn holdout_labels_cannot_change_weight_selection_or_development_models() {
    let ledger = synthetic_ledger();
    let original = train_m4_dual_head_recovery_comparison(&ledger, &config()).unwrap();
    let mut mutated = ledger;
    for row in &mut mutated.rows {
        if original.holdout_event_ids.contains(&row.event_cluster_id) {
            row.actual_up = !row.actual_up;
        }
    }
    let rerun = train_m4_dual_head_recovery_comparison(&mutated, &config()).unwrap();

    assert_eq!(
        original.selected_m2_recovery_weight,
        rerun.selected_m2_recovery_weight
    );
    assert_eq!(
        original.selected_m3_recovery_weight,
        rerun.selected_m3_recovery_weight
    );
    assert_eq!(
        original.exact_training.development_model,
        rerun.exact_training.development_model
    );
    assert_eq!(
        original.blended_training.development_model,
        rerun.blended_training.development_model
    );
}

fn config() -> M4DualHeadTrainingConfig {
    M4DualHeadTrainingConfig {
        training: M4TrainingConfig {
            holdout_events: 8,
            initial_training_events: 8,
            fold_events: 4,
            embargo_events: 1,
            ..M4TrainingConfig::default()
        },
        m2_recovery_weight_grid: vec![0.0, 0.10, 0.25],
        m3_recovery_weight_grid: vec![0.10, 0.25, 0.50],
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
        inputs.push(input(
            &format!("recovered-{index:03}"),
            M2Phase::M3,
            start,
            actual_up,
            M4RecoveryQuality::Partial,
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
    let partial = quality == M4RecoveryQuality::Partial;
    let target = start + 600_000;
    M4RecoveryInputRow {
        event_cluster_id: event.to_string(),
        phase,
        observation_time_ms: target - i64::from(phase.remaining_secs()) * 1_000,
        target_settlement_ms: target,
        actual_up,
        quality,
        method: if quality == M4RecoveryQuality::Exact {
            M4RecoveryMethod::RawCausalSnapshot
        } else {
            M4RecoveryMethod::FrozenProbabilityInversion
        },
        source_id: "fixture".to_string(),
        model_version: Some("fixture".to_string()),
        features: M4RecoveredFeatures {
            z_remaining: (!partial).then_some(1.5 * sign),
            price_change_60s_bps: (phase == M2Phase::M2).then_some(0.3 * sign),
            distance_to_strike_bps: Some(12.0 * sign),
            remaining_volatility_bps: (!partial).then_some(20.0),
        },
        reason: partial.then(|| "missing_remaining_volatility".to_string()),
    }
}
