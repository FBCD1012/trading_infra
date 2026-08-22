use trading_research::{
    ten_minute_m2::M2Phase,
    ten_minute_m4::{
        M4DualHeadDatasetRow, M4FitConfig, M4RecoveryQuality, fit_m4_dual_head_model,
        predict_m4_dual_head_probability, validate_m4_dual_head_model,
    },
};

#[test]
fn m2_and_m3_heads_fit_independently() {
    let first_rows = rows(false);
    let second_rows = rows(true);
    let first = fit_m4_dual_head_model("sha256:one", &first_rows, &M4FitConfig::default()).unwrap();
    let second =
        fit_m4_dual_head_model("sha256:two", &second_rows, &M4FitConfig::default()).unwrap();

    assert_eq!(first.m2.feature_means, second.m2.feature_means);
    assert_eq!(first.m2.feature_scales, second.m2.feature_scales);
    assert_eq!(first.m2.coefficients, second.m2.coefficients);
    assert_eq!(
        first.m2.coefficients,
        vec![
            6.914767092810479e-16,
            1.5204369847945227,
            1.5204369847945216,
            0.0,
        ]
    );
    assert_eq!(
        first.m3.coefficients,
        vec![-5.346159163993459e-16, 2.508594807676042]
    );
    assert_ne!(first.m3.coefficients, second.m3.coefficients);
    assert!(!first.actionable && !second.actionable);
}

#[test]
fn prediction_dispatches_to_the_required_phase_features_only() {
    let model =
        fit_m4_dual_head_model("sha256:dataset", &rows(false), &M4FitConfig::default()).unwrap();
    let cutoff = model.training_cutoff_ms;
    let m2 = row(
        "future-m2",
        M2Phase::M2,
        cutoff + 600_000,
        3.0,
        0.2,
        None,
        true,
    );
    let m3 = row(
        "future-m3",
        M2Phase::M3,
        cutoff + 600_000,
        0.0,
        0.0,
        Some(25.0),
        true,
    );

    let m2_probability = predict_m4_dual_head_probability(&model, &m2)
        .unwrap()
        .up_probability;
    let m3_probability = predict_m4_dual_head_probability(&model, &m3)
        .unwrap()
        .up_probability;
    assert!(m2_probability > 0.5);
    assert!(m3_probability > 0.5);

    let mut missing_z = m2;
    missing_z.z_remaining = None;
    assert!(predict_m4_dual_head_probability(&model, &missing_z).is_err());
    let mut missing_distance = m3;
    missing_distance.distance_to_strike_bps = None;
    assert!(predict_m4_dual_head_probability(&model, &missing_distance).is_err());
}

#[test]
fn model_identity_binds_both_non_actionable_heads() {
    let model =
        fit_m4_dual_head_model("sha256:dataset", &rows(false), &M4FitConfig::default()).unwrap();
    validate_m4_dual_head_model(&model).unwrap();
    let mut changed = model.clone();
    changed.m3.coefficients[1] += 0.01;
    assert!(validate_m4_dual_head_model(&changed).is_err());
    let mut actionable = model;
    actionable.actionable = true;
    assert!(validate_m4_dual_head_model(&actionable).is_err());
}

fn rows(reverse_m3: bool) -> Vec<M4DualHeadDatasetRow> {
    let mut rows = Vec::new();
    for index in 0..60 {
        let actual_up = index % 2 == 0;
        let sign = if actual_up { 1.0 } else { -1.0 };
        let target = 1_800_000_600_000 + i64::from(index) * 600_000;
        rows.push(row(
            &format!("event-{index:03}"),
            M2Phase::M2,
            target,
            2.0 * sign,
            0.2 * sign,
            None,
            actual_up,
        ));
        rows.push(row(
            &format!("event-{index:03}"),
            M2Phase::M3,
            target,
            0.0,
            0.0,
            Some(if reverse_m3 {
                -20.0 * sign
            } else {
                20.0 * sign
            }),
            actual_up,
        ));
    }
    rows
}

fn row(
    event: &str,
    phase: M2Phase,
    target: i64,
    z: f64,
    momentum: f64,
    distance: Option<f64>,
    actual_up: bool,
) -> M4DualHeadDatasetRow {
    M4DualHeadDatasetRow {
        event_cluster_id: event.to_string(),
        phase,
        observation_time_ms: target - i64::from(phase.remaining_secs()) * 1_000,
        target_settlement_ms: target,
        z_remaining: (phase == M2Phase::M2).then_some(z),
        price_change_60s_bps: (phase == M2Phase::M2).then_some(momentum),
        distance_to_strike_bps: distance,
        actual_up,
        event_weight: 0.5,
        source_quality: M4RecoveryQuality::Exact,
        actionable: false,
    }
}
