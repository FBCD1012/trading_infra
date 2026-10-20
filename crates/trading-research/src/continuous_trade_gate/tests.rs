use super::*;
use crate::{
    available_joint::AvailableModel, dynamic_wall_gate::GateRow,
    observable_depth_training::context_names,
};
use serde_json::json;

fn prior() -> String {
    let gate = DynamicGate::fit(
        &[GateRow {
            x: vec![0.; 6],
            base: 0.4,
            expert: 0.8,
            actual_up: true,
        }],
        0,
        20,
        0.01,
    )
    .unwrap();
    json!({"protocol":"joint_available_trade_continuous.v1","continuous":null,
        "trade":{"protocol":"joint_available_trade_dynamic.v1","feature_protocol":"joint_available_trade_features.v1",
        "context_names":context_names(),"depth_names":[],"base_identity":"a".repeat(64),"selected_through_ms":600000,
        "expert":{"width":63,"prior":[0.8,0.2,0.0],"trees":[],"learning_rate":0.1},"gate":gate}}).to_string()
}
fn rows() -> Vec<DatasetRow> {
    (0..100)
        .map(|i| {
            let mut context = vec![0.; 99];
            context[0] = 0.4;
            let mut depth = vec![0.; 19];
            depth[0] = if i % 2 == 0 { 2. } else { 8. };
            depth[13] = if i % 2 == 0 { -0.5 } else { 0.5 };
            DatasetRow {
                window_start_ms: (i + 2) * 600000,
                target_ms: (i + 3) * 600000,
                outcome: if i % 2 == 0 { 1 } else { 0 },
                base: 0.4,
                context,
                depth: Some(depth),
                depth_rejection: None,
            }
        })
        .collect()
}
#[test]
fn trains_conditional_gate_and_roundtrips_without_changing_prior() {
    let p = prior();
    let r = rows();
    let split = r[50].window_start_ms;
    let m = fit(&p, &r, split, true).unwrap();
    assert_eq!(m.prior_json, p);
    assert_eq!(m.feature_names.len(), 7);
    let a = m
        .predict(
            &"a".repeat(64),
            r[50].window_start_ms,
            0.4,
            Some(&r[50].context),
            r[50].depth.as_deref(),
        )
        .unwrap();
    let b = m
        .predict(
            &"a".repeat(64),
            r[51].window_start_ms,
            0.4,
            Some(&r[51].context),
            r[51].depth.as_deref(),
        )
        .unwrap();
    assert_ne!(a.weight, b.weight);
    let again: StateGateModel = serde_json::from_str(&serde_json::to_string(&m).unwrap()).unwrap();
    assert_eq!(
        serde_json::to_value(a).unwrap(),
        serde_json::to_value(
            again
                .predict(
                    &"a".repeat(64),
                    r[50].window_start_ms,
                    0.4,
                    Some(&r[50].context),
                    r[50].depth.as_deref()
                )
                .unwrap()
        )
        .unwrap()
    );
}
#[test]
fn missing_depth_is_exact_old_candidate_and_missing_context_is_original() {
    let p = prior();
    let r = rows();
    let m = fit(&p, &r, r[50].window_start_ms, true).unwrap();
    let x = &r[50];
    let old: AvailableModel = serde_json::from_str(&p).unwrap();
    let expected = old
        .predict(
            &"a".repeat(64),
            x.window_start_ms,
            x.base,
            Some(&x.context),
            None,
        )
        .unwrap();
    let actual = m
        .predict(
            &"a".repeat(64),
            x.window_start_ms,
            x.base,
            Some(&x.context),
            None,
        )
        .unwrap();
    assert_eq!(actual.probability.to_bits(), expected.probability.to_bits());
    assert_eq!(actual.route, "PRIOR_NO_QUALIFIED_DEPTH");
    assert_eq!(
        m.predict(&"a".repeat(64), x.window_start_ms, x.base, None, None)
            .unwrap()
            .probability
            .to_bits(),
        x.base.to_bits()
    );
}
#[test]
fn holdout_and_purged_labels_do_not_change_fitted_models() {
    let p = prior();
    let mut r = rows();
    let t = r[50].window_start_ms;
    for depth in [false, true] {
        let before = serde_json::to_value(fit(&p, &r, t, depth).unwrap()).unwrap();
        for row in &mut r {
            if row.target_ms + 2000 >= t {
                row.outcome = 1 - row.outcome;
            }
        }
        assert_eq!(
            before,
            serde_json::to_value(fit(&p, &r, t, depth).unwrap()).unwrap()
        );
    }
}
#[test]
fn rejects_identity_protocol_future_fit_duplicates_and_bad_depth() {
    let p = prior();
    let mut r = rows();
    let t = r[50].window_start_ms;
    let m = fit(&p, &r, t, true).unwrap();
    let x = &r[50];
    assert!(m
        .predict(
            &"b".repeat(64),
            t,
            0.4,
            Some(&x.context),
            x.depth.as_deref()
        )
        .is_err());
    assert!(m
        .predict(
            &"a".repeat(64),
            t - 600000,
            0.4,
            Some(&x.context),
            x.depth.as_deref()
        )
        .is_err());
    assert!(m
        .predict(&"a".repeat(64), t, 0.4, Some(&x.context), Some(&[0.; 19]))
        .is_err());
    let mut bad = m.clone();
    bad.feature_protocol = "joint_continuous_depth_features.v1".into();
    assert!(bad
        .predict(
            &"a".repeat(64),
            t,
            0.4,
            Some(&x.context),
            x.depth.as_deref()
        )
        .is_err());
    bad = m.clone();
    bad.prior_json.push(' ');
    assert!(bad
        .predict(&"a".repeat(64), t, 0.4, Some(&x.context), None)
        .is_err());
    r.push(r[0].clone());
    assert!(fit(&p, &r, t, true).is_err());
    assert!(fit(&p, &rows()[..70], t, true).is_err());
}
