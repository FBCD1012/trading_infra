use trading_research::ten_minute_path_risk_v2::*;

fn state(windows: usize) -> PathRiskV2FutureOosStateV2 {
    let mut events = Vec::new();
    for index in 0..windows {
        let start = 1_800_000_000_000 + index as i64 * 600_000;
        for phase in [PathRiskV2Phase::M2, PathRiskV2Phase::M3] {
            let id = format!(
                "path-v2:{start}:{}",
                if phase == PathRiskV2Phase::M2 {
                    "m2"
                } else {
                    "m3"
                }
            );
            let observation = start
                + if phase == PathRiskV2Phase::M2 {
                    120_000
                } else {
                    180_000
                };
            let actual = match index % 100 {
                0..=49 => 0.5,
                50..=79 => 1.5,
                80..=94 => 2.5,
                _ => 4.0,
            };
            events.push(PathRiskV2FutureOosEventV2 {
                record_id: id.clone(),
                predicted_at_ms: observation + 100,
                prediction: PathRiskV2LivePredictionV2 {
                    schema_version: PATH_RISK_V2_RAW_PREDICTION_SCHEMA.into(),
                    event_cluster_id: id,
                    phase,
                    window_start_ms: start,
                    observation_time_ms: observation,
                    target_settlement_ms: start + 600_000,
                    predicted_scale_bps: 10.0,
                    regime: [
                        VolatilityRegimeV1::Low,
                        VolatilityRegimeV1::Medium,
                        VolatilityRegimeV1::High,
                    ][index % 3],
                    upper_bps: [1.0, 2.0, 3.0],
                    lower_bps: [1.0, 2.0, 3.0],
                    actionable: false,
                },
                settlement: Some(PathRiskV2FutureSettlementV1 {
                    settlement_time_ms: start + 600_050,
                    settlement_lag_ms: 50,
                    max_up_bps: actual,
                    max_down_bps: actual,
                }),
                actionable: false,
            });
        }
    }
    PathRiskV2FutureOosStateV2 {
        schema_version: "ten_minute_path_risk_v2_future_oos_state.v2".into(),
        identity_sha256: "sha256:test-only".into(),
        updated_at_ms: 1_800_000_000_000 + windows as i64 * 600_000 + 100,
        events,
        actionable: false,
    }
}

fn historical() -> V2CoverageTrainingReportV1 {
    let mut comparisons = Vec::new();
    for phase in [PathRiskV2Phase::M2, PathRiskV2Phase::M3] {
        for side in [PathSideV1::Upper, PathSideV1::Lower] {
            for quantile in [0.5, 0.8, 0.95] {
                let baseline = audit_path_quantile_coverage(
                    &[PathQuantileObservationV1 {
                        window_start_ms: 0,
                        actual: 100.0,
                        prediction: 100.0,
                    }],
                    quantile,
                    1,
                    7,
                )
                .unwrap();
                comparisons.push(V2CoverageComparisonV1 {
                    phase,
                    side,
                    quantile,
                    regime: None,
                    raw: None,
                    calibrated: None,
                    phase_baseline: Some(baseline),
                    v1: None,
                });
            }
        }
    }
    V2CoverageTrainingReportV1 {
        schema_version: "ten_minute_path_risk_v2_coverage_training_report.v1".into(),
        comparisons,
        blockers: Vec::new(),
        historically_eligible_for_future_oos: true,
        actionable: false,
    }
}

#[test]
fn raw_report_uses_raw_quantiles_and_same_observations_for_baseline() {
    let state = state(1);
    let report = build_path_risk_v2_raw_oos_report(&state, &historical()).unwrap();
    assert_eq!(report.prediction_rows, 2);
    assert_eq!(report.complete_windows, 1);
    let metrics: Vec<_> = report
        .metrics
        .iter()
        .filter(|m| m.regime.is_none())
        .collect();
    assert_eq!(metrics.len(), 12);
    for metric in &metrics {
        assert_eq!(metric.sample_count, 1);
        assert_eq!(metric.empirical_coverage, 1.0);
        let prediction = if metric.quantile == 0.5 {
            1.0
        } else if metric.quantile == 0.8 {
            2.0
        } else {
            3.0
        };
        assert_eq!(metric.mean_prediction, prediction);
        assert_eq!(
            metric.pinball_loss,
            pinball_loss_v2(&[0.5], &[prediction], metric.quantile).unwrap()
        );
    }
    let model = metrics.iter().map(|m| m.pinball_loss).sum::<f64>() / 12.0;
    let baseline = metrics
        .iter()
        .map(|m| pinball_loss_v2(&[0.5], &[100.0], m.quantile).unwrap())
        .sum::<f64>()
        / 12.0;
    assert_eq!(
        report.pinball_improvement_vs_frozen_baseline,
        Some((baseline - model) / baseline)
    );
    let json = serde_json::to_string(&report).unwrap();
    assert!(!json.contains("calibrat"));
    assert_eq!(
        report.schema_version,
        "ten_minute_path_risk_v2_future_oos_report.v2"
    );
    assert!(!report.release_ready && !report.actionable);
    assert!(
        report
            .blockers
            .contains(&"complete_windows_below_1000".into())
    );
}

#[test]
fn raw_report_preserves_release_thresholds_and_research_only_authority() {
    let report = build_path_risk_v2_raw_oos_report(&state(1000), &historical()).unwrap();
    assert_eq!(report.complete_rows, 2000);
    assert!(report.release_ready, "{:?}", report.blockers);
    assert!(!report.actionable);
    let short = build_path_risk_v2_raw_oos_report(&state(999), &historical()).unwrap();
    assert!(
        short
            .blockers
            .contains(&"complete_windows_below_1000".into())
    );
    let mut bad_coverage = state(1000);
    for event in &mut bad_coverage.events {
        event.prediction.upper_bps = [0.0; 3];
    }
    let report = build_path_risk_v2_raw_oos_report(&bad_coverage, &historical()).unwrap();
    assert!(
        report
            .blockers
            .contains(&"m2_upper_p80_coverage_error_above_5pct".into())
    );
    assert!(!report.release_ready);
}

#[test]
fn raw_report_missing_or_duplicate_baseline_cannot_claim_improvement() {
    for duplicate in [false, true] {
        let mut historical = historical();
        if duplicate {
            historical
                .comparisons
                .push(historical.comparisons[0].clone());
        } else {
            historical.comparisons.remove(0);
        }
        let report = build_path_risk_v2_raw_oos_report(&state(1000), &historical).unwrap();
        assert_eq!(report.pinball_improvement_vs_frozen_baseline, None);
        assert!(
            report
                .blockers
                .contains(&"pinball_improvement_below_10pct".into())
        );
        assert!(!report.release_ready);
    }
}

#[test]
fn raw_report_rejects_wrong_protocol_duplicates_and_invalid_values() {
    for case in 0..9 {
        let mut state = state(1);
        match case {
            0 => state.schema_version = "ten_minute_path_risk_v2_future_oos_state.v1".into(),
            1 => state.events[0].prediction.schema_version = "unknown".into(),
            2 => state.events.push(state.events[0].clone()),
            3 => state.events[0].prediction.upper_bps[0] = f64::NAN,
            4 => state.events[0].prediction.lower_bps = [3.0, 2.0, 1.0],
            5 => state.events[0].settlement.as_mut().unwrap().max_up_bps = -1.0,
            6 => state.events[0].prediction.actionable = true,
            7 => state.events[0].prediction.event_cluster_id = "wrong".into(),
            _ => state.actionable = true,
        }
        assert!(
            build_path_risk_v2_raw_oos_report(&state, &historical()).is_err(),
            "case {case}"
        );
    }
}

#[test]
fn raw_state_cannot_deserialize_legacy_event_or_extra_calibration_fields() {
    let mut value = serde_json::to_value(state(1)).unwrap();
    let prediction = &mut value["events"][0]["prediction"];
    prediction["calibrated_upper_bps"] = serde_json::json!([1, 2, 3]);
    assert!(serde_json::from_value::<PathRiskV2FutureOosStateV2>(value).is_err());
}

#[test]
fn raw_report_pending_rows_do_not_count_as_settled_windows() {
    let mut state = state(1);
    state.events[1].settlement = None;
    let report = build_path_risk_v2_raw_oos_report(&state, &historical()).unwrap();
    assert_eq!(report.prediction_rows, 2);
    assert_eq!(report.complete_rows, 1);
    assert_eq!(report.complete_windows, 0);
}

#[test]
fn raw_report_rejects_noncausal_or_mismatched_event_times() {
    for case in 0..8 {
        let mut state = state(1);
        let event = &mut state.events[0];
        match case {
            0 => event.predicted_at_ms = event.prediction.window_start_ms,
            1 => event.predicted_at_ms = event.prediction.target_settlement_ms,
            2 => event.prediction.target_settlement_ms += 600_000,
            3 => event.prediction.observation_time_ms = event.predicted_at_ms + 100_000,
            4 => event.settlement.as_mut().unwrap().settlement_time_ms = event.predicted_at_ms,
            5 => event.prediction.window_start_ms = i64::MAX,
            6 => state.updated_at_ms = 0,
            _ => state.identity_sha256.clear(),
        }
        assert!(
            build_path_risk_v2_raw_oos_report(&state, &historical()).is_err(),
            "case {case}"
        );
    }
}

#[test]
fn raw_report_empty_and_single_regime_runs_are_not_release_ready() {
    let empty = build_path_risk_v2_raw_oos_report(&state(0), &historical()).unwrap();
    assert!(empty.metrics.is_empty());
    assert_eq!(empty.pinball_improvement_vs_frozen_baseline, None);
    assert!(!empty.release_ready);
    let mut state = state(1000);
    for event in &mut state.events {
        event.prediction.regime = VolatilityRegimeV1::Low;
    }
    let report = build_path_risk_v2_raw_oos_report(&state, &historical()).unwrap();
    assert!(
        report
            .blockers
            .contains(&"medium_regime_windows_below_100".into())
    );
    assert!(
        report
            .blockers
            .contains(&"high_regime_windows_below_100".into())
    );
    assert!(!report.release_ready);
}
