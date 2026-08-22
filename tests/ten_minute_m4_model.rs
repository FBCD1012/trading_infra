use trading_research::{
    ten_minute_m2::M2Phase,
    ten_minute_m4::{
        M4_FEATURE_NAMES, M4DatasetRow, M4FitConfig, fit_m4_model, predict_m4_probability,
        validate_m4_model,
    },
};

#[test]
fn weighted_model_learns_phase_specific_relationships() {
    let rows = phase_interaction_rows();
    let model = fit_m4_model("sha256:dataset", &rows, &M4FitConfig::default()).unwrap();
    assert_eq!(
        model.coefficients,
        [
            3.517656822859818e-16,
            0.9672103472569037,
            0.9672103472569037,
            2.5960442454378844e-16,
            -1.6081838445636052,
            -1.608183844563605,
            0.0,
        ]
    );
    let m2_up = future_row("future-m2", M2Phase::M2, 2.0, 0.0, model.training_cutoff_ms);
    let m3_same_z = future_row("future-m3", M2Phase::M3, 2.0, 0.0, model.training_cutoff_ms);

    let m2_probability = predict_m4_probability(&model, &m2_up)
        .unwrap()
        .up_probability;
    let m3_probability = predict_m4_probability(&model, &m3_same_z)
        .unwrap()
        .up_probability;
    assert!(m2_probability > 0.70, "M2 probability={m2_probability}");
    assert!(m3_probability < 0.30, "M3 probability={m3_probability}");
    assert!(model.coefficients[4].abs() > 0.1);
    assert!(!model.actionable);
}

#[test]
fn event_weight_preserving_duplication_leaves_fit_unchanged() {
    let rows = phase_interaction_rows();
    let mut duplicated = Vec::new();
    for row in &rows {
        let mut first = row.clone();
        first.event_weight *= 0.5;
        let mut second = first.clone();
        second.event_cluster_id = format!("{}-copy", row.event_cluster_id);
        duplicated.extend([first, second]);
    }
    let config = M4FitConfig::default();
    let original = fit_m4_model("sha256:same-logical-data", &rows, &config).unwrap();
    let expanded = fit_m4_model("sha256:same-logical-data", &duplicated, &config).unwrap();

    for (left, right) in original.coefficients.iter().zip(expanded.coefficients) {
        assert!((left - right).abs() < 1e-9, "{left} != {right}");
    }
    for (left, right) in original.feature_means.iter().zip(expanded.feature_means) {
        assert!((left - right).abs() < 1e-12);
    }
    for (left, right) in original.feature_scales.iter().zip(expanded.feature_scales) {
        assert!((left - right).abs() < 1e-12);
    }
}

#[test]
fn normalization_uses_training_only_and_inference_is_deterministic_and_causal() {
    let rows = phase_interaction_rows();
    let model = fit_m4_model("sha256:training", &rows, &M4FitConfig::default()).unwrap();
    let means_before = model.feature_means;
    let future = future_row(
        "outlier",
        M2Phase::M2,
        1_000.0,
        -500.0,
        model.training_cutoff_ms,
    );
    let first = predict_m4_probability(&model, &future).unwrap();
    let second = predict_m4_probability(&model, &future).unwrap();
    assert_eq!(first, second);
    assert!(first.up_probability.is_finite());
    assert!((first.up_probability + first.down_probability - 1.0).abs() < 1e-12);
    assert_eq!(model.feature_means, means_before);

    let mut non_prior = future.clone();
    non_prior.observation_time_ms = model.training_cutoff_ms;
    assert!(predict_m4_probability(&model, &non_prior).is_err());
    let mut non_finite = future;
    non_finite.features[0] = f64::NAN;
    assert!(predict_m4_probability(&model, &non_finite).is_err());
}

#[test]
fn artifact_hash_binds_contract_parameters_cutoff_and_dataset() {
    let model = fit_m4_model(
        "sha256:dataset-a",
        &phase_interaction_rows(),
        &M4FitConfig::default(),
    )
    .unwrap();
    validate_m4_model(&model).unwrap();

    let mutations = [
        {
            let mut value = model.clone();
            value.schema_version.push_str("-changed");
            value
        },
        {
            let mut value = model.clone();
            value.feature_names[0].push_str("-changed");
            value
        },
        {
            let mut value = model.clone();
            value.coefficients[0] += 0.01;
            value
        },
        {
            let mut value = model.clone();
            value.l2_penalty += 0.01;
            value
        },
        {
            let mut value = model.clone();
            value.training_cutoff_ms += 1;
            value
        },
        {
            let mut value = model.clone();
            value.dataset_sha256 = "sha256:dataset-b".to_string();
            value
        },
    ];
    for mutation in mutations {
        assert!(validate_m4_model(&mutation).is_err());
    }

    let mut actionable = model;
    actionable.actionable = true;
    assert!(validate_m4_model(&actionable).is_err());
    assert_eq!(M4_FEATURE_NAMES.len() + 1, actionable.coefficients.len());
}

fn phase_interaction_rows() -> Vec<M4DatasetRow> {
    let mut rows = Vec::new();
    for index in 0..80 {
        let actual_up = index % 2 == 0;
        let sign = if actual_up { 1.0 } else { -1.0 };
        let target = 1_800_000_600_000 + i64::from(index) * 600_000;
        rows.push(training_row(
            &format!("event-{index:03}"),
            M2Phase::M2,
            target,
            2.0 * sign,
            0.2 * sign,
            actual_up,
            0.5,
        ));
        rows.push(training_row(
            &format!("event-{index:03}"),
            M2Phase::M3,
            target,
            -2.0 * sign,
            -0.2 * sign,
            actual_up,
            0.5,
        ));
    }
    rows
}

fn training_row(
    event: &str,
    phase: M2Phase,
    target: i64,
    z: f64,
    momentum: f64,
    actual_up: bool,
    weight: f64,
) -> M4DatasetRow {
    let phase_is_m3 = f64::from(phase == M2Phase::M3);
    M4DatasetRow {
        event_cluster_id: event.to_string(),
        phase,
        observation_time_ms: target - i64::from(phase.remaining_secs()) * 1_000,
        target_settlement_ms: target,
        features: [
            z,
            momentum,
            phase_is_m3,
            z * phase_is_m3,
            momentum * phase_is_m3,
            0.0,
        ],
        baseline_distance_to_strike_bps: Some(z * 10.0),
        actual_up,
        event_weight: weight,
        session: "us".to_string(),
        volatility_regime: "low".to_string(),
        actionable: false,
    }
}

fn future_row(
    event: &str,
    phase: M2Phase,
    z: f64,
    momentum: f64,
    training_cutoff_ms: i64,
) -> M4DatasetRow {
    let observation = training_cutoff_ms + 1;
    let target = observation + i64::from(phase.remaining_secs()) * 1_000;
    training_row(event, phase, target, z, momentum, false, 1.0)
}
