use trading_research::{
    adaptive_near_depth::feature_names,
    observable_depth_training::{DatasetRow, context_names, fit_adaptive},
};

fn rows() -> Vec<DatasetRow> {
    (0..210)
        .map(|i| {
            let start = 86400000 + i as i64 * 600000;
            let mut context = vec![0.; context_names().len()];
            context[0] = 0.4;
            let mut depth = vec![0.; feature_names().len()];
            depth[0] = 5.;
            depth[13] = if i % 2 == 0 { 0.8 } else { -0.8 };
            DatasetRow {
                window_start_ms: start,
                target_ms: start + 600000,
                outcome: i % 2,
                base: 0.4,
                context,
                depth: Some(depth),
                depth_rejection: None,
            }
        })
        .collect()
}

#[test]
fn separate_protocol_and_holdout_labels_cannot_change_adaptive_fit() {
    let mut r = rows();
    let gate = r[100].window_start_ms;
    let test = r[155].window_start_ms;
    let a = fit_adaptive(&r, gate, test, "a".repeat(64)).unwrap();
    for row in r.iter_mut().skip(155) {
        row.outcome = 1 - row.outcome;
    }
    let b = fit_adaptive(&r, gate, test, "a".repeat(64)).unwrap();
    let value = serde_json::to_value(&a.model).unwrap();
    assert_eq!(value, serde_json::to_value(&b.model).unwrap());
    assert_eq!(value["protocol"], "joint_adaptive_near_depth_dynamic.v1");
    let (p, w) = a
        .model
        .predict(&"a".repeat(64), test, 0.4123456789, &r[0].context, None)
        .unwrap();
    assert_eq!(p.to_bits(), 0.4123456789f64.to_bits());
    assert_eq!(w, 0.);
    assert!(
        a.model
            .predict(&"b".repeat(64), test, 0.4, &r[0].context, None)
            .is_err()
    );
    assert!(
        a.model
            .predict(&"a".repeat(64), test, 0.4, &r[0].context, Some(&[0.; 63]))
            .is_err()
    );
    assert!(
        a.model
            .predict(&"a".repeat(64), gate, 0.4, &r[0].context, None)
            .is_err()
    );
}

#[test]
fn changing_gate_labels_can_change_weights_but_not_the_frozen_expert() {
    let mut r = rows();
    let gate = r[100].window_start_ms;
    let test = r[155].window_start_ms;
    let a = fit_adaptive(&r, gate, test, "a".repeat(64)).unwrap();
    for row in r.iter_mut().take(155).skip(100) {
        row.outcome = 1 - row.outcome;
    }
    let b = fit_adaptive(&r, gate, test, "a".repeat(64)).unwrap();
    let av = serde_json::to_value(&a.model).unwrap();
    let bv = serde_json::to_value(&b.model).unwrap();
    assert_eq!(av["expert"], bv["expert"]);
    assert_ne!(av["gate"], bv["gate"]);
    assert!(a.predictions.iter().any(|p| p.weight > 0.));
    assert!(b.predictions.iter().all(|p| p.weight == 0.));
}

#[test]
fn prospective_adapter_reports_missing_receipts_and_preserves_base() {
    use trading_research::adaptive_near_depth::predict_received;
    let r = rows();
    let test = r[155].window_start_ms;
    let fitted = fit_adaptive(&r, r[100].window_start_ms, test, "a".repeat(64)).unwrap();
    let p = predict_received(
        &fitted.model,
        &"a".repeat(64),
        test,
        0.4123456789,
        &r[0].context,
        &[],
        "BTCUSDT",
    )
    .unwrap();
    assert_eq!(p.probability.to_bits(), 0.4123456789_f64.to_bits());
    assert_eq!(p.weight, 0.);
    assert_eq!(p.radius_bps, None);
    assert_eq!(p.rejection.as_deref(), Some("ADAPTIVE_MISSING_PHASE"));
}

#[test]
fn continuous_model_is_separately_versioned_and_never_fits_holdout_labels() {
    use trading_research::{
        adaptive_near_depth::{predict_received, predict_received_continuous},
        observable_depth_training::fit_continuous,
    };
    let mut r = rows();
    for row in &mut r {
        row.depth.as_mut().unwrap()[0] = 7.43;
    }
    let gate = r[100].window_start_ms;
    let test = r[155].window_start_ms;
    let a = fit_continuous(&r, gate, test, "a".repeat(64)).unwrap();
    for row in r.iter_mut().skip(155) {
        row.outcome = 1 - row.outcome;
    }
    let b = fit_continuous(&r, gate, test, "a".repeat(64)).unwrap();
    let av = serde_json::to_value(&a.model).unwrap();
    assert_eq!(av, serde_json::to_value(&b.model).unwrap());
    assert_eq!(av["protocol"], "joint_continuous_depth_dynamic.v1");
    assert!(a.model.is_continuous());
    let p = predict_received_continuous(
        &a.model,
        &"a".repeat(64),
        test,
        0.4123456789,
        &r[0].context,
        &[],
        "BTCUSDT",
    )
    .unwrap();
    assert_eq!(p.probability.to_bits(), 0.4123456789_f64.to_bits());
    assert_eq!(p.weight, 0.);
    assert!(
        predict_received(
            &a.model,
            &"a".repeat(64),
            test,
            0.4,
            &r[0].context,
            &[],
            "BTCUSDT"
        )
        .is_err()
    );
    let old = fit_adaptive(&r, gate, test, "a".repeat(64)).unwrap();
    assert!(
        predict_received_continuous(
            &old.model,
            &"a".repeat(64),
            test,
            0.4,
            &r[0].context,
            &[],
            "BTCUSDT"
        )
        .is_err()
    );
}
