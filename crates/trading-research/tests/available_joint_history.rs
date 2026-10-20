use trading_research::{
    available_joint_history::{fit_fold, run},
    dynamic_joint_live::features::correction_inputs,
    historical_dynamic_enhancement::EvidenceRow,
    observable_depth_training::{DatasetRow, context_names},
};

fn fixture() -> (Vec<DatasetRow>, Vec<EvidenceRow>, Vec<(String, i64, i64)>) {
    let start = 86_400_000;
    let cuts = [0, 110, 170, 230, 320].map(|i| start + i * 600_000);
    let names = [
        "correction_fit",
        "correction_select",
        "correction_calibrate",
        "test",
    ];
    let blocks = (0..4)
        .map(|i| (names[i].into(), cuts[i], cuts[i + 1]))
        .collect();
    let mut rows = vec![];
    let mut evidence = vec![];
    for i in 0..320 {
        let t = start + i * 600_000;
        // Preserve the original source's strict label-end-before-block-end purge.
        if cuts.contains(&(t + 600_000)) {
            continue;
        }
        let partition = names[(0..4).find(|&j| t >= cuts[j] && t < cuts[j + 1]).unwrap()];
        let mut context = vec![0.; context_names().len()];
        context[0] = 0.4;
        context[22] = if i % 2 == 0 { 0.8 } else { -0.8 };
        let inputs = correction_inputs(
            0.4,
            &context[3..12],
            &context[12..18],
            &context[45..72],
            &context[18..45],
        )
        .unwrap();
        evidence.push(EvidenceRow {
            event_id: format!("test:{t}"),
            window_start_ms: t,
            target_settlement_ms: t + 600_000,
            fold: 0,
            partition: partition.into(),
            base_selected_through_ms: start - 1,
            joint_selected_through_ms: start - 1,
            inputs,
            actual_up: i % 2 == 0,
        });
        rows.push(DatasetRow {
            window_start_ms: t,
            target_ms: t + 600_000,
            outcome: (i % 2) as usize,
            base: 0.4,
            context,
            depth: None,
            depth_rejection: Some("NO_LOCAL_DEPTH".into()),
        });
    }
    (rows, evidence, blocks)
}

#[test]
fn combines_two_old_gate_blocks_but_keeps_test_ids() {
    let (rows, e, blocks) = fixture();
    let result = fit_fold(&rows, &e, &blocks, "a".repeat(64), 86_400_000 - 1).unwrap();
    assert_eq!(
        result.report["stage_eligible_counts"],
        serde_json::json!([109, 118, 89])
    );
    assert_eq!(
        result
            .predictions
            .iter()
            .map(|p| p.window_start_ms)
            .collect::<Vec<_>>(),
        e.iter()
            .filter(|r| r.partition == "test")
            .map(|r| r.window_start_ms)
            .collect::<Vec<_>>()
    );
    let model = serde_json::to_value(result.model).unwrap();
    assert_eq!(model["expert"]["width"], 63);
    assert_eq!(model["depth_names"], serde_json::json!([]));
}

#[test]
fn rejects_future_base_and_misaligned_fold_rows() {
    let (mut rows, mut e, blocks) = fixture();
    assert!(fit_fold(&rows, &e, &blocks, "a".repeat(64), 86_400_000).is_err());
    rows[0].outcome = 1 - rows[0].outcome;
    assert!(fit_fold(&rows, &e, &blocks, "a".repeat(64), 86_400_000 - 1).is_err());
    rows[0].outcome = 1 - rows[0].outcome;
    e[0].fold = 1;
    assert!(fit_fold(&rows, &e, &blocks, "a".repeat(64), 86_400_000 - 1).is_err());
}

#[test]
fn test_labels_do_not_fit_expert_or_gate() {
    let (mut rows, mut e, blocks) = fixture();
    let a = fit_fold(&rows, &e, &blocks, "a".repeat(64), 86_400_000 - 1).unwrap();
    for (r, e) in rows.iter_mut().zip(&mut e) {
        if e.partition == "test" {
            r.outcome = 1 - r.outcome;
            e.actual_up = !e.actual_up;
        }
    }
    let b = fit_fold(&rows, &e, &blocks, "a".repeat(64), 86_400_000 - 1).unwrap();
    assert_eq!(
        serde_json::to_value(a.model).unwrap(),
        serde_json::to_value(b.model).unwrap()
    );
    e.swap(0, 1);
    rows.swap(0, 1);
    assert!(fit_fold(&rows, &e, &blocks, "a".repeat(64), 86_400_000 - 1).is_err());
}

#[test]
fn existing_output_is_never_overwritten() {
    let p = std::path::Path::new(".");
    assert!(
        run(p, p, p)
            .unwrap_err()
            .to_string()
            .contains("IMMUTABLE_OUTPUT_EXISTS")
    );
}

#[test]
fn changed_parent_protocol_stops_before_any_training_output() {
    use std::fs;
    let dir = std::env::temp_dir().join(format!(
        "available-history-hash-{}-{}",
        std::process::id(),
        chrono::Utc::now().timestamp_nanos_opt().unwrap()
    ));
    fs::create_dir(&dir).unwrap();
    fs::write(dir.join("protocol.json"), b"{}").unwrap();
    fs::write(
        dir.join("report.json"),
        serde_json::to_vec(&serde_json::json!({"protocol_sha256":"not-the-hash"})).unwrap(),
    )
    .unwrap();
    let output = dir.join("output");
    assert!(
        run(&dir, &dir, &output)
            .unwrap_err()
            .to_string()
            .contains("HISTORY_PROTOCOL_HASH")
    );
    assert!(!output.exists());
    fs::remove_dir_all(dir).unwrap();
}
