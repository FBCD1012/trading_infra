use trading_research::observable_depth_training::{DatasetRow, context_names, fit};

fn rows() -> Vec<DatasetRow> {
    (0..210)
        .map(|i| {
            let start = 86_400_000 + (i as i64) * 600_000;
            let mut context = vec![0.; context_names().len()];
            context[0] = 0.4;
            context[1] = 0.5;
            context[2] = 0.5;
            DatasetRow {
                window_start_ms: start,
                target_ms: start + 600000,
                outcome: i % 2,
                base: 0.4,
                context,
                depth: Some(vec![i as f64 % 3.; 63]),
                depth_rejection: None,
            }
        })
        .collect()
}

#[test]
fn holdout_labels_cannot_change_frozen_model_and_missing_depth_is_exact_base() {
    let mut r = rows();
    let gate = r[100].window_start_ms;
    let test = r[155].window_start_ms;
    let a = fit(&r, gate, test, "a".repeat(64)).unwrap();
    for row in r.iter_mut().skip(155) {
        row.outcome = 1 - row.outcome;
    }
    let b = fit(&r, gate, test, "a".repeat(64)).unwrap();
    assert_eq!(
        serde_json::to_value(&a.model).unwrap(),
        serde_json::to_value(&b.model).unwrap()
    );
    let (p, w) = a
        .model
        .predict(&"a".repeat(64), test, 0.4123456789, &r[0].context, None)
        .unwrap();
    assert_eq!(p.to_bits(), 0.4123456789f64.to_bits());
    assert_eq!(w, 0.);
    assert!(
        a.model
            .predict(&"a".repeat(64), test, f64::NAN, &r[0].context, None)
            .is_err()
    );
    assert!(
        a.model
            .predict(&"b".repeat(64), test, 0.4, &r[0].context, None)
            .is_err()
    );
    assert!(
        a.model
            .predict(
                &"a".repeat(64),
                r[0].window_start_ms,
                0.4,
                &r[0].context,
                None
            )
            .is_err()
    );
    let mut malformed = serde_json::to_value(&a.model).unwrap();
    malformed["expert"]["width"] = serde_json::json!(1);
    let malformed: trading_research::observable_depth_training::ObservableModel =
        serde_json::from_value(malformed).unwrap();
    assert!(
        malformed
            .predict(
                &"a".repeat(64),
                test,
                0.4,
                &r[0].context,
                r[0].depth.as_deref()
            )
            .is_err()
    );
}

#[test]
fn duplicates_crossing_labels_and_feature_width_are_not_silently_accepted() {
    let r = rows();
    let gate = r[100].window_start_ms;
    let test = r[155].window_start_ms;
    let mut duplicate = r.clone();
    duplicate[1] = duplicate[0].clone();
    assert!(fit(&duplicate, gate, test, "a".repeat(64)).is_err());
    let mut invalid = r.clone();
    invalid[0].target_ms += 1;
    assert!(fit(&invalid, gate, test, "a".repeat(64)).is_err());
    let mut invalid = r.clone();
    invalid[0].depth.as_mut().unwrap().pop();
    assert!(fit(&invalid, gate, test, "a".repeat(64)).is_err());
}
