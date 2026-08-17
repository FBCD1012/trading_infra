use std::collections::BTreeMap;

use trading_system::research::probability_metrics::{
    BinaryForecastObservation, ProbabilityMetricPolicy, probability_diagnostics,
};
use trading_system::research::ten_minute_m2::{M2Phase, m2_probability_metrics};
use trading_system::research::ten_minute_m4::{M4ScoredRow, m4_probability_diagnostics};

#[test]
fn shared_probability_kernel_scores_weighted_binary_forecasts() {
    let rows = vec![
        observation("a", 0.8, true, 2.0),
        observation("b", 0.6, false, 1.0),
        observation("c", 0.2, false, 1.0),
    ];
    let diagnostics = probability_diagnostics(&rows, &ProbabilityMetricPolicy::m4_compatible())
        .expect("shared diagnostics");

    assert_eq!(diagnostics.row_count, 3);
    assert_eq!(diagnostics.independent_events, 3);
    assert!((diagnostics.effective_event_weight - 4.0).abs() < 1e-12);
    assert!((diagnostics.brier - 0.12).abs() < 1e-12);
    let expected_log_loss = (2.0 * -0.8_f64.ln() - 0.4_f64.ln() - 0.8_f64.ln()) / 4.0;
    assert!((diagnostics.log_loss - expected_log_loss).abs() < 1e-12);
    assert!((diagnostics.auc - 1.0).abs() < 1e-12);
    assert!((diagnostics.ece - 0.3).abs() < 1e-12);
    assert!((diagnostics.high_confidence_event_weight - 3.0).abs() < 1e-12);
    assert_eq!(diagnostics.high_confidence_error_rate, Some(0.0));
    assert_eq!(diagnostics.reliability_bins.len(), 10);
}

#[test]
fn shared_kernel_matches_existing_m2_and_m4_metric_contracts() {
    let tuples = vec![
        (10_i64, 0.81, true),
        (20_i64, 0.63, false),
        (30_i64, 0.44, true),
        (40_i64, 0.19, false),
    ];
    let m2 = m2_probability_metrics(&tuples, 0.70).expect("M2 metrics");
    let shared_m2_rows = tuples
        .iter()
        .map(|(time, probability, actual)| BinaryForecastObservation {
            event_id: time.to_string(),
            observation_time_ms: *time,
            target_time_ms: time + 1,
            up_probability: *probability,
            actual_up: *actual,
            weight: 1.0,
            strata: BTreeMap::new(),
        })
        .collect::<Vec<_>>();
    let shared_m2 = probability_diagnostics(
        &shared_m2_rows,
        &ProbabilityMetricPolicy::m2_compatible(0.70),
    )
    .expect("shared M2 metrics");
    close(m2.brier, shared_m2.brier);
    close(m2.log_loss, shared_m2.log_loss);
    close(m2.auc, shared_m2.auc);
    close(m2.ece, shared_m2.ece);
    close(m2.calibration_intercept, shared_m2.calibration_intercept);
    close(m2.calibration_slope, shared_m2.calibration_slope);
    assert_eq!(
        m2.high_confidence_events as f64,
        shared_m2.high_confidence_event_weight
    );
    assert_eq!(
        m2.high_confidence_error_rate,
        shared_m2.high_confidence_error_rate
    );

    let m4_rows = vec![
        m4_row("a", M2Phase::M2, 0.82, true, 0.5),
        m4_row("a", M2Phase::M3, 0.68, true, 0.5),
        m4_row("b", M2Phase::M2, 0.57, false, 0.5),
        m4_row("b", M2Phase::M3, 0.23, false, 0.5),
    ];
    let m4 = m4_probability_diagnostics(&m4_rows, 0.70).expect("M4 metrics");
    let shared_m4_rows = m4_rows
        .iter()
        .map(|row| BinaryForecastObservation {
            event_id: row.event_cluster_id.clone(),
            observation_time_ms: row.observation_time_ms,
            target_time_ms: row.target_settlement_ms,
            up_probability: row.up_probability,
            actual_up: row.actual_up,
            weight: row.event_weight,
            strata: BTreeMap::from([
                ("phase".to_owned(), format!("{:?}", row.phase)),
                ("session".to_owned(), row.session.clone()),
                (
                    "volatility_regime".to_owned(),
                    row.volatility_regime.clone(),
                ),
            ]),
        })
        .collect::<Vec<_>>();
    let shared_m4 = probability_diagnostics(
        &shared_m4_rows,
        &ProbabilityMetricPolicy::m4_compatible_with_threshold(0.70),
    )
    .expect("shared M4 metrics");
    close(m4.overall.brier, shared_m4.brier);
    close(m4.overall.log_loss, shared_m4.log_loss);
    close(m4.overall.auc, shared_m4.auc);
    close(m4.overall.ece, shared_m4.ece);
    close(
        m4.overall.calibration_intercept,
        shared_m4.calibration_intercept,
    );
    close(m4.overall.calibration_slope, shared_m4.calibration_slope);
    assert_eq!(m4.reliability_bins.len(), shared_m4.reliability_bins.len());
}

fn observation(
    event_id: &str,
    up_probability: f64,
    actual_up: bool,
    weight: f64,
) -> BinaryForecastObservation {
    BinaryForecastObservation {
        event_id: event_id.to_owned(),
        observation_time_ms: 1,
        target_time_ms: 2,
        up_probability,
        actual_up,
        weight,
        strata: BTreeMap::new(),
    }
}

fn m4_row(
    event_id: &str,
    phase: M2Phase,
    probability: f64,
    actual_up: bool,
    weight: f64,
) -> M4ScoredRow {
    M4ScoredRow {
        event_cluster_id: event_id.to_owned(),
        phase,
        observation_time_ms: 1,
        target_settlement_ms: 2,
        up_probability: probability,
        actual_up,
        event_weight: weight,
        session: "us".to_owned(),
        volatility_regime: "low".to_owned(),
    }
}

fn close(left: f64, right: f64) {
    assert!((left - right).abs() < 1e-12, "{left} != {right}");
}
