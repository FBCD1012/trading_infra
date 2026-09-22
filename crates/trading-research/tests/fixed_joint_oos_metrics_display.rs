use serde_json::{Value, json};
use trading_research::{fixed_joint_oos::PROTOCOL, fixed_joint_oos_display::evaluation_card};

fn report() -> Value {
    json!({
        "schema_version": PROTOCOL, "model_sha256": "model-a", "future_oos": true,
        "calibrated": false, "actionable": false,
        "scored_windows": 8, "pending": 2, "flat_windows": 1,
        "unavailable_settlements": 3,
        "metrics": {
            "fixed_m2": {"log_loss": 99.0},
            "interactive_path": {"events": 8, "log_loss": 0.5903, "auc": 0.8231,
                "brier": 0.2006, "ece_10_bins": 0.1234}
        }
    })
}

#[test]
fn projects_only_joint_metrics_and_authoritative_sample_counts() {
    let text = evaluation_card(&report(), "model-a").unwrap();
    assert!(text.contains("有效结算窗口：8｜待结算：2｜平价：1｜不可用结算：3"));
    for label in [
        "Log Loss ↓：0.5903",
        "AUC ↑：0.8231",
        "Brier ↓：0.2006",
        "ECE ↓：0.1234",
    ] {
        assert!(text.contains(label), "missing {label}: {text}");
    }
    assert!(text.contains("未校准") && !text.contains("99.0000"));
    assert!(!text.contains('\x1b'));
}

#[test]
fn no_scored_outcomes_do_not_fabricate_zero_metrics() {
    let mut r = report();
    r["scored_windows"] = json!(0);
    r["metrics"]["interactive_path"] = Value::Null;
    let text = evaluation_card(&r, "model-a").unwrap();
    for metric in ["Log Loss ↓", "AUC ↑", "Brier ↓", "ECE ↓"] {
        assert!(text.contains(&format!("{metric}：不可用")));
    }
    assert!(!text.contains("0.0000"));
}

#[test]
fn one_class_auc_is_unavailable_without_hiding_other_metrics() {
    let mut r = report();
    r["metrics"]["interactive_path"]["auc"] = Value::Null;
    let text = evaluation_card(&r, "model-a").unwrap();
    assert!(text.contains("AUC ↑：不可用（尚未包含涨跌两类样本）"));
    assert!(text.contains("Log Loss ↓：0.5903"));
}

#[test]
fn missing_or_invalid_metrics_are_unavailable_not_zero_or_one_class_auc() {
    let mut r = report();
    r["metrics"]["interactive_path"] = json!({"events": 8,
        "log_loss": -1.0, "auc": 1.1, "brier": "bad", "ece_10_bins": 2.0});
    let text = evaluation_card(&r, "model-a").unwrap();
    for metric in ["Log Loss ↓", "AUC ↑", "Brier ↓", "ECE ↓"] {
        assert!(text.contains(&format!("{metric}：不可用")));
    }
    assert!(!text.contains("尚未包含"));
    r["metrics"]["interactive_path"] = json!({"events": 8});
    assert!(!evaluation_card(&r, "model-a").unwrap().contains("尚未包含"));
}

#[test]
fn rejects_mismatched_identity_protocol_or_sample_basis() {
    assert!(evaluation_card(&report(), "other-model").is_err());
    for (field, value) in [
        ("schema_version", json!("old-protocol")),
        ("future_oos", json!(false)),
        ("calibrated", json!(true)),
        ("actionable", json!(true)),
        ("pending", Value::Null),
    ] {
        let mut r = report();
        r[field] = value;
        assert!(evaluation_card(&r, "model-a").is_err(), "{field}");
    }
    let mut r = report();
    r["metrics"]["interactive_path"]["events"] = json!(9);
    assert!(evaluation_card(&r, "model-a").is_err());
    r["metrics"]["interactive_path"] = Value::Null;
    assert!(evaluation_card(&r, "model-a").is_err());
}

#[test]
fn renders_the_existing_scorers_values_without_recalculating_or_rescaling() {
    use trading_research::raw_joint_model::{Evidence, probability_metrics};
    let rows: Vec<_> = [false, true]
        .into_iter()
        .enumerate()
        .map(|(index, actual_up)| Evidence {
            event_id: format!("window-{index}"),
            window_start_ms: index as i64 * 600_000,
            target_settlement_ms: (index as i64 + 1) * 600_000,
            base_trained_through_ms: -1,
            p2: 0.5,
            p3: 0.5,
            path: vec![],
            actual_up,
        })
        .collect();
    let mut r = report();
    r["scored_windows"] = json!(2);
    r["metrics"]["interactive_path"] = probability_metrics(&rows, &[0.2, 0.8]).unwrap();
    let text = evaluation_card(&r, "model-a").unwrap();
    assert!(text.contains("Log Loss ↓：0.2231｜AUC ↑：1.0000"));
    assert!(text.contains("Brier ↓：0.0400｜ECE ↓：0.2000"));
    assert!(text.contains("有效结算窗口：2｜待结算：2"));
}
