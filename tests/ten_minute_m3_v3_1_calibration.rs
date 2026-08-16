use trading_system::research::ten_minute_m2::{
    M2Candidate, M2FutureEvent, M3V3CalibrationParameters, M3V31BetaParameters,
    M3V31CalibrationArtifact, M3V31CalibrationMethod, M3V31MethodSpec, M3V31NestedConfig,
    M3V31PiecewiseParameters, calibrate_m3_v3_1_probability, fit_m3_v3_1_method,
    fit_m3_v3_1_nested, freeze_m3_v3_1_calibration_artifact, m2_probability_metrics,
    m3_v3_1_candidate_blockers, validate_m3_v3_1_calibration_artifact,
};

#[test]
fn method_inference_is_monotone_stable_versioned_and_non_actionable() {
    let methods = [
        M3V31CalibrationMethod::Identity { input_clip: 1e-6 },
        M3V31CalibrationMethod::Platt(M3V3CalibrationParameters {
            intercept: -0.1,
            slope: 1.2,
            input_clip: 1e-6,
        }),
        M3V31CalibrationMethod::Beta(M3V31BetaParameters {
            intercept: -0.1,
            alpha: 1.2,
            beta: 0.8,
            input_clip: 1e-6,
            l2_penalty: 0.01,
        }),
        M3V31CalibrationMethod::MonotonePiecewise(M3V31PiecewiseParameters {
            knots: vec![0.0, 0.2, 0.4, 0.6, 0.8, 1.0],
            values: vec![0.02, 0.18, 0.35, 0.63, 0.84, 0.98],
            input_clip: 1e-6,
            prior_strength: 40.0,
        }),
    ];
    for method in methods {
        let predictions = [0.0, 0.1, 0.3, 0.5, 0.7, 0.9, 1.0]
            .into_iter()
            .map(|probability| {
                calibrate_m3_v3_1_probability(&method, probability).expect("calibrate")
            })
            .collect::<Vec<_>>();
        assert!(predictions.iter().all(|value| (0.0..1.0).contains(value)));
        assert!(predictions.windows(2).all(|pair| pair[0] <= pair[1]));
    }

    let identity = M3V31CalibrationMethod::Identity { input_clip: 1e-6 };
    assert!((calibrate_m3_v3_1_probability(&identity, 0.73).unwrap() - 0.73).abs() < 1e-12);

    let artifact: M3V31CalibrationArtifact = freeze_m3_v3_1_calibration_artifact(
        "v2-identity",
        "m3-v2-model",
        1_000,
        200,
        identity,
        "nested-config-hash",
    )
    .expect("freeze v3.1 artifact");
    validate_m3_v3_1_calibration_artifact(&artifact).expect("validate artifact");
    assert_eq!(artifact.schema_version, "ten-minute-m3-calibration.v3.1");
    assert!(!artifact.artifact_sha256.is_empty());
    assert!(!artifact.actionable);

    let mut actionable = artifact.clone();
    actionable.actionable = true;
    assert!(validate_m3_v3_1_calibration_artifact(&actionable).is_err());

    let invalid_beta = M3V31CalibrationMethod::Beta(M3V31BetaParameters {
        alpha: -0.1,
        ..match methods_beta_fixture() {
            M3V31CalibrationMethod::Beta(parameters) => parameters,
            _ => unreachable!(),
        }
    });
    assert!(calibrate_m3_v3_1_probability(&invalid_beta, 0.5).is_err());
}

fn methods_beta_fixture() -> M3V31CalibrationMethod {
    M3V31CalibrationMethod::Beta(M3V31BetaParameters {
        intercept: 0.0,
        alpha: 1.0,
        beta: 1.0,
        input_clip: 1e-6,
        l2_penalty: 0.01,
    })
}

#[test]
fn candidate_fitting_learns_asymmetry_and_shrinks_sparse_piecewise_bins() {
    let mut asymmetric = Vec::new();
    let mut index = 0_i64;
    for raw_probability in [0.1_f64, 0.3, 0.5, 0.7, 0.9] {
        let target_probability = beta_target(raw_probability, -0.35, 1.55, 0.65);
        let up_events = (target_probability * 100.0).round() as usize;
        for sample in 0..100 {
            asymmetric.push(event(index, raw_probability, sample < up_events));
            index += 1;
        }
    }
    let beta = fit_m3_v3_1_method(
        &asymmetric,
        &M3V31MethodSpec::Beta { l2_penalty: 0.1 },
        1e-6,
    )
    .expect("fit beta");
    let M3V31CalibrationMethod::Beta(parameters) = &beta else {
        panic!("expected beta method");
    };
    assert!(parameters.alpha >= 0.0 && parameters.beta >= 0.0);
    assert!((parameters.alpha - parameters.beta).abs() > 0.2);
    let raw_metrics = metrics_for(
        &asymmetric,
        &M3V31CalibrationMethod::Identity { input_clip: 1e-6 },
    );
    let beta_metrics = metrics_for(&asymmetric, &beta);
    assert!(beta_metrics.brier < raw_metrics.brier);
    assert!(beta_metrics.log_loss < raw_metrics.log_loss);

    let sparse = (0..120)
        .map(|sample| {
            let probability = match sample % 4 {
                0 => 0.15,
                1 => 0.35,
                2 => 0.65,
                _ => 0.85,
            };
            let actual_up = match probability {
                value if value < 0.2 => sample % 10 < 1,
                value if value < 0.4 => sample % 10 < 2,
                value if value < 0.8 => sample % 10 < 8,
                _ => sample % 10 < 9,
            };
            event(sample, probability, actual_up)
        })
        .collect::<Vec<_>>();
    let weak = fit_m3_v3_1_method(
        &sparse,
        &M3V31MethodSpec::MonotonePiecewise {
            prior_strength: 10.0,
        },
        1e-6,
    )
    .expect("fit weak piecewise prior");
    let strong = fit_m3_v3_1_method(
        &sparse,
        &M3V31MethodSpec::MonotonePiecewise {
            prior_strength: 100.0,
        },
        1e-6,
    )
    .expect("fit strong piecewise prior");
    let (
        M3V31CalibrationMethod::MonotonePiecewise(weak),
        M3V31CalibrationMethod::MonotonePiecewise(strong),
    ) = (&weak, &strong)
    else {
        panic!("expected piecewise methods");
    };
    assert!(weak.values.windows(2).all(|pair| pair[0] <= pair[1]));
    assert!(strong.values.windows(2).all(|pair| pair[0] <= pair[1]));
    let weak_distance = weak
        .values
        .iter()
        .zip(&weak.knots)
        .map(|(value, knot)| (value - knot).abs())
        .sum::<f64>();
    let strong_distance = strong
        .values
        .iter()
        .zip(&strong.knots)
        .map(|(value, knot)| (value - knot).abs())
        .sum::<f64>();
    assert!(strong_distance < weak_distance);
    assert_eq!(
        strong.clone(),
        match fit_m3_v3_1_method(
            &sparse,
            &M3V31MethodSpec::MonotonePiecewise {
                prior_strength: 100.0,
            },
            1e-6,
        )
        .unwrap()
        {
            M3V31CalibrationMethod::MonotonePiecewise(parameters) => parameters,
            _ => unreachable!(),
        }
    );
}

#[test]
fn nested_selection_is_causal_deterministic_and_ece_guarded() {
    let probabilities = [0.1_f64, 0.3, 0.5, 0.7, 0.9];
    let asymmetric = (0..600)
        .map(|index| {
            let probability = probabilities[index % probabilities.len()];
            let target = beta_target(probability, -0.35, 1.55, 0.65);
            let cycle = index / probabilities.len();
            let actual_up = (cycle * 37 + index % probabilities.len() * 11) % 100
                < (target * 100.0).round() as usize;
            event(index as i64, probability, actual_up)
        })
        .collect::<Vec<_>>();
    let config = M3V31NestedConfig {
        frozen_cutoff_ms: asymmetric.last().unwrap().target_settlement_ms,
        min_events: 300,
        outer_initial_training_events: 240,
        outer_fold_events: 60,
        inner_initial_training_events: 120,
        inner_fold_events: 40,
        min_selected_fitted_outer_folds: 2,
        ..M3V31NestedConfig::default()
    };

    let output = fit_m3_v3_1_nested(&asymmetric, "source-v2", &config).expect("nested fit");
    assert!(output.report.folds.len() >= 2);
    assert!(
        output
            .report
            .folds
            .iter()
            .all(|fold| fold.train_through_ms < fold.validation_start_ms)
    );
    assert!(output.report.challenger_outer_metrics.brier < output.report.raw_outer_metrics.brier);
    assert!(
        output.report.challenger_outer_metrics.log_loss < output.report.raw_outer_metrics.log_loss
    );
    assert!(
        output.report.challenger_outer_metrics.ece
            <= output.report.raw_outer_metrics.ece + config.max_ece_regression + 1e-12
    );
    assert!(output.report.accepted);
    assert!(output.artifact.is_some());
    assert_eq!(
        output,
        fit_m3_v3_1_nested(&asymmetric, "source-v2", &config).expect("repeat nested fit")
    );

    let final_validation_start = output.report.folds.last().unwrap().train_events;
    let mut changed_future = asymmetric.clone();
    for item in &mut changed_future[final_validation_start..] {
        item.actual_up = !item.actual_up;
    }
    let changed =
        fit_m3_v3_1_nested(&changed_future, "source-v2", &config).expect("changed future fit");
    assert_eq!(
        output.report.folds.last().unwrap().selected_spec,
        changed.report.folds.last().unwrap().selected_spec
    );

    let flat = (0..600)
        .map(|index| event(index, 0.5, index % 2 == 0))
        .collect::<Vec<_>>();
    let rejected = fit_m3_v3_1_nested(&flat, "source-v2", &config).expect("flat nested fit");
    assert!(!rejected.report.accepted);
    assert!(rejected.artifact.is_none());

    let blockers = m3_v3_1_candidate_blockers(
        &metric_fixture(0.20, 0.60, 0.09),
        &metric_fixture(0.21, 0.61, 0.08),
        0.0,
    );
    assert!(
        blockers
            .iter()
            .any(|item| item == "ece_worse_than_identity")
    );
}

fn metric_fixture(
    brier: f64,
    log_loss: f64,
    ece: f64,
) -> trading_system::research::ten_minute_m2::M2ProbabilityMetrics {
    trading_system::research::ten_minute_m2::M2ProbabilityMetrics {
        events: 100,
        brier,
        log_loss,
        auc: 0.7,
        ece,
        calibration_intercept: 0.0,
        calibration_slope: 1.0,
        high_confidence_events: 10,
        high_confidence_error_rate: Some(0.2),
    }
}

fn beta_target(probability: f64, intercept: f64, alpha: f64, beta: f64) -> f64 {
    let logit = intercept + alpha * probability.ln() - beta * (1.0 - probability).ln();
    1.0 / (1.0 + (-logit).exp())
}

fn metrics_for(
    events: &[M2FutureEvent],
    method: &M3V31CalibrationMethod,
) -> trading_system::research::ten_minute_m2::M2ProbabilityMetrics {
    let predictions = events
        .iter()
        .map(|event| {
            (
                event.target_settlement_ms,
                calibrate_m3_v3_1_probability(method, event.up_probability).unwrap(),
                event.actual_up,
            )
        })
        .collect::<Vec<_>>();
    m2_probability_metrics(&predictions, 0.7).unwrap()
}

fn event(index: i64, probability: f64, actual_up: bool) -> M2FutureEvent {
    M2FutureEvent {
        candidate: M2Candidate::M3DistanceShadow,
        model_version: "m3-v2-model".to_string(),
        event_cluster_id: format!("event-{index:05}"),
        observation_time_ms: 1_000_000 + index * 600_000,
        target_settlement_ms: 1_480_000 + index * 600_000,
        up_probability: probability,
        actual_up,
        session: "us".to_string(),
        volatility_regime: "low".to_string(),
        actionable: false,
    }
}
