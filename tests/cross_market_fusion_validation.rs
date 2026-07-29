use trading_system::{
    features::poly_two_leg_time::SamplePhase,
    research::cross_market_fusion_validation::{
        FUSION_BENCHMARK_FEATURE_ALLOWLIST, FusionBenchmarkExample, FusionBenchmarkFeaturesV1,
        FusionValidationRow, chronological_event_split, evaluate_future_fusion_validation,
        event_group_weights, fit_logistic_benchmark,
    },
};

fn validation_row(
    event_id: &str,
    phase: SamplePhase,
    sample_time_ms: i64,
    actual_up: bool,
) -> FusionValidationRow {
    FusionValidationRow {
        event_id: event_id.into(),
        observation_id: format!("{event_id}:{phase:?}"),
        phase,
        sample_time_ms,
        target_markout_ms: sample_time_ms + 600,
        actual_up,
        base_rate_up_probability: 0.50,
        poly_up_probability: 0.55,
        binance_up_probability: 0.50,
        logistic_up_probability: if actual_up { 0.52 } else { 0.48 },
        fused_up_probability: if actual_up { 0.80 } else { 0.20 },
    }
}

#[test]
fn chronological_split_keeps_events_whole_and_training_strictly_prior() {
    let rows = (0..20)
        .flat_map(|event| {
            [SamplePhase::M0, SamplePhase::M3]
                .into_iter()
                .map(move |phase| {
                    validation_row(
                        &format!("event-{event}"),
                        phase,
                        event * 1_000 + phase.minute(),
                        event % 2 == 0,
                    )
                })
        })
        .collect::<Vec<_>>();
    let split = chronological_event_split(&rows, 0.70).expect("split");

    assert!(split.training_events.is_disjoint(&split.validation_events));
    assert!(split.training_through_ms < split.validation_from_ms);
    for row in &rows {
        let in_train = split.training_events.contains(&row.event_id);
        let in_validation = split.validation_events.contains(&row.event_id);
        assert_ne!(in_train, in_validation);
    }
}

#[test]
fn four_phases_from_one_event_have_total_weight_one() {
    let rows = [
        SamplePhase::M0,
        SamplePhase::M3,
        SamplePhase::M5,
        SamplePhase::M8,
    ]
    .into_iter()
    .map(|phase| validation_row("same-event", phase, 1_000 + phase.minute(), true))
    .collect::<Vec<_>>();
    let weights = event_group_weights(&rows);

    assert!((weights.iter().sum::<f64>() - 1.0).abs() < 1e-12);
    assert!(weights.iter().all(|weight| (*weight - 0.25).abs() < 1e-12));
}

#[test]
fn logistic_benchmark_uses_only_declared_pre_settlement_features() {
    assert!(
        FUSION_BENCHMARK_FEATURE_ALLOWLIST
            .iter()
            .all(|name| !name.contains("outcome") && !name.contains("settlement"))
    );
    let training = (0..60)
        .map(|index| benchmark_example(index, index < 30, 1_000 + index as i64))
        .collect::<Vec<_>>();
    let validation = vec![
        benchmark_example(100, true, 20_000),
        benchmark_example(101, false, 20_001),
    ];
    let predictions = fit_logistic_benchmark(&training, &validation).expect("logistic benchmark");

    assert_eq!(predictions.len(), 2);
    assert!(predictions[0].up_probability > predictions[1].up_probability);
    assert!(
        predictions
            .iter()
            .all(|item| (0.0..=1.0).contains(&item.up_probability))
    );
}

#[test]
fn logistic_benchmark_rejects_event_overlap_or_future_trained_rows() {
    let training = vec![benchmark_example(1, true, 2_000)];
    let overlapping = vec![benchmark_example(1, true, 3_000)];
    assert!(fit_logistic_benchmark(&training, &overlapping).is_err());

    let future_training = vec![benchmark_example(1, true, 4_000)];
    let earlier_validation = vec![benchmark_example(2, false, 3_000)];
    assert!(fit_logistic_benchmark(&future_training, &earlier_validation).is_err());
}

#[test]
fn future_validation_computes_metrics_and_requires_beating_every_benchmark() {
    let mut rows = Vec::new();
    for event in 0..40 {
        let actual_up = event % 2 == 0;
        for phase in [
            SamplePhase::M0,
            SamplePhase::M3,
            SamplePhase::M5,
            SamplePhase::M8,
        ] {
            rows.push(validation_row(
                &format!("event-{event}"),
                phase,
                10_000 + event * 1_000 + phase.minute(),
                actual_up,
            ));
        }
    }
    let summary = evaluate_future_fusion_validation(&rows, 9_000, 30, 500);

    assert_eq!(summary.independent_events, 40);
    assert!(summary.fused.brier < summary.base_rate.brier);
    assert!(summary.fused.brier < summary.poly_only.brier);
    assert!(summary.fused.brier < summary.binance_only.brier);
    assert!(summary.fused.brier < summary.logistic.brier);
    assert!(summary.fused.log_loss.is_finite());
    assert!(summary.fused.ece.is_finite());
    assert!(summary.calibration_slope.is_some());
    assert!(summary.calibration_intercept.is_some());
    assert!(summary.event_payoff_ev.is_some());
    assert!(summary.event_payoff_ev_ci_lower.unwrap() > 0.0);
    assert!(summary.shadow_actionable);

    let mut worse = rows;
    for row in &mut worse {
        row.logistic_up_probability = row.fused_up_probability;
    }
    let blocked = evaluate_future_fusion_validation(&worse, 9_000, 30, 500);
    assert!(!blocked.shadow_actionable);
    assert!(
        blocked
            .blockers
            .contains(&"fused_brier_not_better_than_logistic".to_string())
    );
}

#[test]
fn bootstrap_resamples_independent_events_not_phase_rows() {
    let rows = [
        SamplePhase::M0,
        SamplePhase::M3,
        SamplePhase::M5,
        SamplePhase::M8,
    ]
    .into_iter()
    .map(|phase| validation_row("one-winning-event", phase, 10_000, true))
    .collect::<Vec<_>>();
    let summary = evaluate_future_fusion_validation(&rows, 9_000, 1, 200);

    assert_eq!(summary.independent_events, 1);
    assert_eq!(summary.event_payoff_ev, Some(0.8));
    assert_eq!(summary.event_payoff_ev_ci_lower, Some(0.8));
    assert_eq!(summary.event_payoff_ev_ci_upper, Some(0.8));
}

fn benchmark_example(event: usize, actual_up: bool, sample_time_ms: i64) -> FusionBenchmarkExample {
    let strong_up = actual_up;
    FusionBenchmarkExample {
        event_id: format!("benchmark-{event}"),
        observation_id: format!("benchmark-{event}:M0"),
        sample_time_ms,
        target_markout_ms: sample_time_ms + 600,
        actual_up,
        features: FusionBenchmarkFeaturesV1 {
            sample_phase: SamplePhase::M0,
            poly_up_probability: if strong_up { 0.80 } else { 0.20 },
            binance_up_probability: if strong_up { 0.65 } else { 0.35 },
            logit_probability_gap: if strong_up { 0.70 } else { -0.70 },
            gap_change_10s: if strong_up { 0.10 } else { -0.10 },
            gap_change_30s: if strong_up { 0.20 } else { -0.20 },
            quote_age_ms: 100,
            spread: 0.02,
            volatility_bucket: 1,
        },
    }
}
