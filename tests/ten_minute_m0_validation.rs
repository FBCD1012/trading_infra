use trading_system::research::{
    ten_minute_m0_probability::M0ScoredEvent,
    ten_minute_m0_validation::{
        M0ProbabilityReadiness, M0ValidationRequirements, evaluate_m0_future_oos,
    },
};

const HOUR_MS: i64 = 3_600_000;
const DAY_MS: i64 = 24 * HOUR_MS;

fn calibrated_events(count: usize, model_probability: bool) -> Vec<M0ScoredEvent> {
    (0..count)
        .map(|index| {
            let group = index / 10;
            let within = index % 10;
            let high_up = group % 2 == 0;
            let actual_up = if high_up {
                f64::from(within < 7)
            } else {
                f64::from(within < 3)
            };
            let calibrated_probability = if high_up { 0.70 } else { 0.30 };
            let probability = if model_probability {
                calibrated_probability
            } else {
                0.50
            };
            let session_hour = [1, 9, 17][index % 3];
            let day = (index / 3) as i64;
            let target_ms = 1_800_000_000_000 + day * DAY_MS + i64::from(session_hour) * HOUR_MS;
            M0ScoredEvent {
                event_cluster_id: format!("event-{index:04}"),
                sample_time_ms: target_ms - 600_000,
                target_ms,
                probability,
                raw_structural_up_probability: 0.50,
                actual_up,
                flat: false,
                remaining_volatility_bps: Some([5.0, 10.0, 20.0][index % 3]),
                internal_missing_count: if index % 2 == 0 { 0 } else { 3 },
            }
        })
        .collect()
}

fn requirements() -> M0ValidationRequirements {
    M0ValidationRequirements {
        min_future_events: 240,
        min_future_span_hours: 48,
        min_events_per_session: 50,
        min_events_per_volatility_bucket: 50,
        min_high_confidence_events: 50,
        max_ece: 0.04,
        min_calibration_slope: 0.80,
        max_calibration_slope: 1.20,
        max_abs_calibration_intercept: 0.15,
        max_high_confidence_calibration_gap: 0.10,
        min_slice_events: 30,
        max_slice_brier_degradation: 0.02,
        bootstrap_iterations: 2_000,
        bootstrap_seed: 0x4d30_4f4f_5301,
    }
}

#[test]
fn insufficient_future_cohort_reports_event_span_session_volatility_and_confidence_blockers() {
    let events = calibrated_events(3, true);

    let report = evaluate_m0_future_oos(
        &events,
        &[],
        events[0].sample_time_ms - 1,
        7.5,
        15.0,
        &requirements(),
    );

    assert_eq!(
        report.readiness,
        M0ProbabilityReadiness::ResearchProbability
    );
    for prefix in [
        "events<",
        "span<",
        "session:",
        "volatility:",
        "high_confidence_events<",
    ] {
        assert!(
            report
                .blockers
                .iter()
                .any(|value| value.starts_with(prefix)),
            "missing blocker prefix {prefix}: {:?}",
            report.blockers
        );
    }
}

#[test]
fn overconfident_wrong_probabilities_fail_every_probability_quality_family() {
    let mut events = calibrated_events(300, true);
    for event in &mut events {
        event.probability = if event.actual_up > 0.5 { 0.05 } else { 0.95 };
    }

    let report = evaluate_m0_future_oos(
        &events,
        &[],
        events[0].sample_time_ms - 1,
        7.5,
        15.0,
        &requirements(),
    );

    for blocker in [
        "brier_not_better_than_0.25",
        "brier_not_better_than_base",
        "brier_not_better_than_raw",
        "brier_improvement_ci_crosses_zero",
        "log_loss_not_better_than_base",
        "log_loss_not_better_than_raw",
        "ece_above_limit",
        "calibration_slope_out_of_range",
        "high_confidence_miscalibrated",
    ] {
        assert!(
            report.blockers.iter().any(|value| value == blocker),
            "missing {blocker}: {:?}",
            report.blockers
        );
    }
    assert!(
        report
            .blockers
            .iter()
            .any(|value| value.starts_with("slice_degradation:"))
    );
}

#[test]
fn representative_calibrated_future_cohort_passes_all_hard_gates() {
    let events = calibrated_events(300, true);

    let report = evaluate_m0_future_oos(
        &events,
        &[],
        events[0].sample_time_ms - 1,
        7.5,
        15.0,
        &requirements(),
    );

    assert_eq!(report.readiness, M0ProbabilityReadiness::FutureOosPassed);
    assert!(report.blockers.is_empty(), "{:?}", report.blockers);
    assert!(report.internal.brier < 0.25);
    assert!(report.internal.brier < report.internal.raw_brier);
    assert!(report.internal.log_loss < report.internal.raw_log_loss);
    assert!(report.internal.ece <= 0.04);
    assert_eq!(report.session_events.values().sum::<usize>(), 300);
    assert_eq!(report.volatility_events.values().sum::<usize>(), 300);
}

#[test]
fn poly_challenger_is_compared_only_on_identical_event_ids() {
    let internal = calibrated_events(300, false);
    let mut poly = calibrated_events(240, true);
    let report = evaluate_m0_future_oos(
        &internal,
        &poly,
        internal[0].sample_time_ms - 1,
        7.5,
        15.0,
        &requirements(),
    );
    let comparison = report.poly_comparison.expect("matched comparison");
    assert_eq!(comparison.matched_events, 240);
    assert!(comparison.poly_brier < comparison.internal_brier);
    assert!(comparison.poly_log_loss < comparison.internal_log_loss);
    assert!(comparison.enhancement_useful);
    assert!(comparison.blockers.is_empty());

    poly.push(M0ScoredEvent {
        event_cluster_id: "unknown-poly-event".to_string(),
        ..poly[0].clone()
    });
    let report = evaluate_m0_future_oos(
        &internal,
        &poly,
        internal[0].sample_time_ms - 1,
        7.5,
        15.0,
        &requirements(),
    );
    let comparison = report.poly_comparison.expect("mismatched comparison");
    assert!(!comparison.enhancement_useful);
    assert!(
        comparison
            .blockers
            .iter()
            .any(|value| value == "poly_event_set_not_a_subset_of_internal")
    );
}
