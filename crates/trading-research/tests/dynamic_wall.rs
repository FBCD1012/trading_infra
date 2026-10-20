use trading_research::dynamic_wall_gate::{DynamicGate, GateRow};
use trading_research::dynamic_wall_lifecycle::{LifecyclePoint, project_episode};

fn rows() -> Vec<GateRow> {
    (0..160)
        .map(|i| GateRow {
            x: vec![f64::from(i >= 80)],
            base: 0.5,
            expert: 0.9,
            actual_up: if i < 80 { i % 10 != 0 } else { i % 10 == 0 },
        })
        .collect()
}

#[test]
fn gate_learns_different_intervention_from_evidence_not_constant_half() {
    let gate = DynamicGate::fit(&rows(), 1, 30, 0.01).unwrap();
    assert!(gate.weight(&[0.]).unwrap() > 0.8);
    assert!(gate.weight(&[1.]).unwrap() < 0.01);
}

#[test]
fn no_evidence_is_bit_exact_fallback_and_round_trip_is_stable() {
    let gate = DynamicGate::fit(&rows(), 1, 30, 0.01).unwrap();
    let base = 0.4863116624611743_f64;
    assert_eq!(gate.blend(base, None).unwrap().0.to_bits(), base.to_bits());
    let restored: DynamicGate =
        serde_json::from_slice(&serde_json::to_vec(&gate).unwrap()).unwrap();
    assert_eq!(
        gate.blend(base, Some((0.81, &[0.]))).unwrap(),
        restored.blend(base, Some((0.81, &[0.]))).unwrap()
    );
    assert!(gate.weight(&[f64::NAN]).is_err());
    assert!(gate.blend(1.1, None).is_err());
}

fn point(t: i64) -> LifecyclePoint {
    LifecyclePoint {
        run_id: "run".into(),
        config_hash: "config".into(),
        wall_id: "wall".into(),
        observed_at_ms: t,
        available_at_ms: Some(t + 1),
        sequence: t as u64,
        bid: true,
        inner_price: 99.,
        outer_price: 99.,
        mid_price: 100.,
        quantity: 10.,
        peak_quantity: 10.,
        executed: 0.,
        cancelled: 0.,
        refilled: 0.,
        distance_bps: 100.,
        healthy: true,
        attribution_complete: true,
        visible: true,
    }
}

#[test]
fn lifecycle_uses_same_wall_deltas_and_does_not_read_future() {
    let mut b = point(1500);
    b.executed = 5.;
    b.refilled = 4.;
    b.cancelled = 1.;
    let mut future = point(2000);
    future.executed = 100.;
    future.available_at_ms = Some(3000);
    let result = project_episode(&[point(1000), b.clone(), future], 2100, 1000).unwrap();
    assert_eq!(result.executed, 5.);
    assert_eq!(result.refilled, 4.);
    assert_eq!(result.cancelled, 1.);
    assert_eq!(result.last_available_at_ms, 1501);
    b.wall_id = "different".into();
    assert!(project_episode(&[point(1000), b], 2100, 1000).is_err());
}

#[test]
fn lifecycle_never_treats_unknown_availability_pending_or_gaps_as_zero() {
    let mut unknown = point(1500);
    unknown.available_at_ms = None;
    assert!(project_episode(&[point(1000), unknown], 1600, 1000).is_err());
    let mut pending = point(1500);
    pending.attribution_complete = false;
    assert!(project_episode(&[point(1000), pending], 1600, 1000).is_err());
    let mut gap = point(1500);
    gap.healthy = false;
    assert!(project_episode(&[point(1000), gap, point(2000)], 2100, 1000).is_err());
    assert!(project_episode(&[point(1000), point(3000)], 3100, 1000).is_err());
}

#[test]
fn lifecycle_rejects_counter_reset_and_identity_or_price_band_change() {
    let mut a = point(1000);
    a.executed = 5.;
    assert!(project_episode(&[a, point(1500)], 1600, 1000).is_err());
    let mut b = point(1500);
    b.run_id = "new-run".into();
    assert!(project_episode(&[point(1000), b], 1600, 1000).is_err());
    let mut b = point(1500);
    b.inner_price = 98.;
    assert!(project_episode(&[point(1000), b], 1600, 1000).is_err());
}

#[test]
fn late_delivery_does_not_make_old_observations_fresh() {
    let mut a = point(1000);
    a.available_at_ms = Some(4500);
    let mut b = point(1500);
    b.available_at_ms = Some(4600);
    assert!(project_episode(&[a, b], 5000, 2000).is_err());
}

#[test]
fn archive_audit_does_not_count_manifests_without_payload_as_training_data() {
    let root = std::env::temp_dir().join(format!("dynamic-wall-audit-{}", std::process::id()));
    std::fs::create_dir_all(&root).unwrap();
    let manifest = serde_json::json!({"schema_version":"wall_fact_partition_manifest.v1","stream_name":"wall_lifecycle","record_schema_version":"wall_lifecycle.v2","symbol":"BTCUSDT","run_id":"r","config_hash":"h","hour_start_ms":600000,"hour_end_ms":4200000,"row_count":20,"first_observed_at_ms":600001,"last_observed_at_ms":900000,"uncompressed_sha256":"absent","gzip_sha256":"absent","relative_gzip_path":"missing.csv.gz","relative_manifest_path":"hour.manifest.json","created_at_ms":4200001});
    std::fs::write(
        root.join("hour.manifest.json"),
        serde_json::to_vec(&manifest).unwrap(),
    )
    .unwrap();
    let report = trading_research::dynamic_wall_audit::audit(&root, &[600000]).unwrap();
    assert_eq!(report["missing_payload_partitions"], 1);
    assert_eq!(report["verified_rows"], 0);
    assert_eq!(report["training_ready"], false);
}

#[test]
fn chronological_trainer_rejects_insufficient_history_without_fake_metrics() {
    let result = trading_research::dynamic_wall_training::fit_evaluate(&[]);
    assert!(result.is_err());
}

#[test]
fn research_cli_preserves_failure_evidence_and_never_overwrites_output() {
    let nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let root =
        std::env::temp_dir().join(format!("dynamic-wall-cli-{}-{nonce}", std::process::id()));
    std::fs::create_dir(&root).unwrap();
    let input = root.join("input.json");
    let output = root.join("evidence");
    std::fs::write(&input, br#"{"malformed_dataset":true}"#).unwrap();
    let run = || {
        std::process::Command::new(env!("CARGO_BIN_EXE_dynamic_wall_research"))
            .arg("train")
            .arg("--dataset")
            .arg(&input)
            .arg("--output")
            .arg(&output)
            .output()
            .unwrap()
    };
    assert!(!run().status.success());
    let failure = std::fs::read(output.join("failure.json"))
        .expect("failed parsing must leave failure evidence");
    assert!(!output.join("report.json").exists());
    assert!(!run().status.success());
    assert_eq!(std::fs::read(output.join("failure.json")).unwrap(), failure);
}

#[test]
fn calibration_groups_equal_probabilities_before_pooling() {
    use trading_research::dynamic_wall_training::IsotonicCalibration;
    let c = IsotonicCalibration::fit(&[
        (0.1, true),
        (0.1, false),
        (0.2, false),
        (0.2, true),
        (0.2, true),
        (0.2, true),
    ])
    .unwrap();
    assert!((c.predict(0.1).unwrap() - 0.5).abs() < 1e-12);
    assert!((c.predict(0.2).unwrap() - 0.75).abs() < 1e-12);
}

#[test]
fn protected_test_labels_cannot_change_expert_gate_or_calibrator() {
    use trading_research::dynamic_wall_training::{TrainingRow, fit_evaluate};
    let mut rows = vec![];
    for day in 10..14 {
        for i in 1..65 {
            let start = day * 86400000 + i * 600000;
            let mut a = point(start + 178000);
            a.sequence = 1;
            let mut b = point(start + 179000);
            b.sequence = 2;
            b.executed = if i % 2 == 0 { 1. } else { 5. };
            rows.push(TrainingRow {
                window_start_ms: start,
                target_ms: start + 600000,
                base_trained_through_ms: 1,
                base: 0.5,
                context: vec![f64::from(i % 2 == 0)],
                context_available_at_ms: start + 179001,
                source_sha256: vec!["a".repeat(64)],
                lifecycle: vec![a, b],
                actual_up: i % 2 == 0,
            });
        }
    }
    let first = fit_evaluate(&rows).unwrap();
    let mut degraded = rows.clone();
    degraded
        .last_mut()
        .unwrap()
        .lifecycle
        .last_mut()
        .unwrap()
        .healthy = false;
    let degraded_report = fit_evaluate(&degraded).unwrap();
    let last = degraded_report["predictions"]
        .as_array()
        .unwrap()
        .last()
        .unwrap();
    assert_eq!(last["eligible"], false);
    assert_eq!(last["dynamic"], last["base"]);
    assert!(
        last["lifecycle_rejection"]
            .as_str()
            .unwrap()
            .contains("INCOMPLETE")
    );
    for r in rows
        .iter_mut()
        .filter(|r| r.window_start_ms >= 13 * 86400000)
    {
        r.actual_up = !r.actual_up;
    }
    let second = fit_evaluate(&rows).unwrap();
    for key in ["expert", "gate", "calibration"] {
        assert_eq!(first[key], second[key]);
    }
    assert_ne!(first["metrics"], second["metrics"]);
}
