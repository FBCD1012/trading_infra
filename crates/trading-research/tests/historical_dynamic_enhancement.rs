use trading_research::historical_dynamic_enhancement::{
    DepthPoint, EvidenceRow, PreparedRow, fit_family, optional_family, parse_depth,
    parse_depth_audited, range_features, range_features_checked, validate_inventory, validate_rows,
    validate_trade_alignment,
};

fn depth(t: i64, bid: f64, ask: f64) -> DepthPoint {
    DepthPoint {
        time_ms: t,
        bid: [bid, bid * 2., bid * 3.],
        ask: [ask, ask * 2., ask * 3.],
    }
}
#[test]
fn range_depth_never_uses_future_or_stale_snapshot() {
    let start = 600_000;
    let mut points = vec![
        depth(start, 10., 10.),
        depth(start + 120_000, 15., 10.),
        depth(start + 180_000, 20., 10.),
    ];
    let original = range_features(&points, start).unwrap();
    points.push(depth(start + 180_001, 1_000_000., 1.));
    assert_eq!(range_features(&points, start).unwrap(), original);
    assert!(range_features(&points[..1], start).is_err());
    assert!(range_features(&[], start).is_err());
    assert_eq!(
        original.observed_at_ms,
        [start, start + 120_000, start + 180_000]
    );
    assert!((original.values[0] - 1. / 3.).abs() < 1e-12);
}
#[test]
fn aggregate_depth_parser_rejects_conflicts_and_nonmonotone_bands() {
    let header = "timestamp,percentage,depth,notional\n";
    let mut csv = header.to_string();
    for (band, value) in [
        (-2., 30.),
        (-1., 20.),
        (-0.2, 10.),
        (0.2, 10.),
        (1., 20.),
        (2., 30.),
    ] {
        csv.push_str(&format!("2026-07-01 00:00:04,{band},1,{value}\n"));
    }
    assert_eq!(parse_depth(&csv).unwrap().len(), 1);
    let conflict = format!("{csv}2026-07-01 00:00:04,-0.2,1,12\n");
    assert!(parse_depth(&conflict).is_err());
    assert!(parse_depth(&csv.replace("-2,1,30", "-2,1,5")).is_err());
}
#[test]
fn later_invalid_depth_does_not_reject_earlier_window() {
    let mut csv = "timestamp,percentage,depth,notional\n".to_string();
    for sec in [0, 120, 180, 240] {
        for (band, value) in [
            (-2., 30.),
            (-1., 20.),
            (-0.2, 10.),
            (0.2, 10.),
            (1., 20.),
            (2., 30.),
        ] {
            let value = if sec == 240 && band == -2. { 1. } else { value };
            csv.push_str(&format!(
                "2026-07-01 00:{:02}:00,{band},1,{value}\n",
                sec / 60
            ));
        }
    }
    let (points, bad) = parse_depth_audited(&csv).unwrap();
    let t = points[0].time_ms;
    assert_eq!(bad, vec![t + 240_000]);
    assert!(range_features_checked(&points, &bad, t).is_ok());
    assert!(range_features_checked(&points, &bad, t + 60_000).is_err());
}
fn row(t: i64, partition: &str, up: bool) -> PreparedRow {
    let x = if up { 0.9 } else { 0.1 };
    PreparedRow {
        evidence: EvidenceRow {
            event_id: format!("test:{t}"),
            window_start_ms: t,
            target_settlement_ms: t + 600_000,
            fold: 0,
            partition: partition.into(),
            base_selected_through_ms: 0,
            joint_selected_through_ms: 0,
            inputs: vec![0.55; 103],
            actual_up: up,
        },
        depth: Some(
            trading_research::historical_dynamic_enhancement::RangeFeatures {
                values: vec![x; 12],
                observed_at_ms: [t, t + 120_000, t + 180_000],
            },
        ),
        depth_rejection: None,
    }
}
#[test]
fn stage_validation_rejects_future_base_and_touching_label() {
    let blocks = vec![
        ("correction_fit".into(), 600_000, 60_000_000),
        ("correction_select".into(), 60_000_000, 120_000_000),
        ("correction_calibrate".into(), 120_000_000, 180_000_000),
        ("test".into(), 180_000_000, 240_000_000),
    ];
    let mut rows = vec![row(600_000, "correction_fit", true)];
    validate_rows(&rows, &blocks).unwrap();
    rows[0].evidence.joint_selected_through_ms = 600_000;
    assert!(validate_rows(&rows, &blocks).is_err());
    rows[0] = row(59_400_000, "correction_fit", true);
    assert!(validate_rows(&rows, &blocks).is_err());
}
#[test]
fn trade_columns_are_phase180_phase120_then_difference() {
    let mut r = row(600_000, "correction_fit", true);
    let a = (0..27).map(|i| i as f64).collect::<Vec<_>>();
    let b = (0..27).map(|i| 100. + i as f64).collect::<Vec<_>>();
    r.evidence.inputs.truncate(22);
    r.evidence.inputs.extend(&b);
    r.evidence.inputs.extend(&a);
    r.evidence
        .inputs
        .extend(b.iter().zip(&a).map(|(b, a)| b - a));
    validate_trade_alignment(&r.evidence, &a, &b).unwrap();
    r.evidence.inputs[76] += 1.;
    assert!(validate_trade_alignment(&r.evidence, &a, &b).is_err());
}
#[test]
fn missing_depth_training_does_not_discard_base_and_trade_windows() {
    let rows = (0..100)
        .map(|i| {
            let mut r = row(600_000 + i * 600_000, "correction_fit", i % 2 == 0);
            r.depth = None;
            r
        })
        .collect::<Vec<_>>();
    assert!(optional_family(&rows, "range_depth").unwrap().is_none());
}
#[test]
fn incomplete_fold_population_cannot_be_reported_complete() {
    let report = serde_json::json!({"source_rows":9273,"test_rows":4674,"folds":[{"fold":0,"counts":[0,0,0,0,2,2,2,4674]}]});
    assert!(validate_inventory(&report, 9273, 2).is_err());
    validate_inventory(&report, 9273, 1).unwrap();
    assert!(validate_inventory(&report, 9272, 1).is_err());
}
#[test]
fn holdout_labels_cannot_change_fit_and_missing_depth_falls_back() {
    let mut rows = Vec::new();
    for (s, part) in [
        "correction_fit",
        "correction_select",
        "correction_calibrate",
        "test",
    ]
    .iter()
    .enumerate()
    {
        for i in 0..100 {
            rows.push(row(
                600_000 + (s as i64 * 200 + i) * 600_000,
                part,
                i % 2 == 0,
            ));
        }
    }
    let a = fit_family(&rows, "range_depth").unwrap();
    for r in rows.iter_mut().filter(|r| r.evidence.partition == "test") {
        r.evidence.actual_up = !r.evidence.actual_up;
    }
    let b = fit_family(&rows, "range_depth").unwrap();
    assert_eq!(
        serde_json::to_value(&a).unwrap(),
        serde_json::to_value(&b).unwrap()
    );
    let mut missing = rows.last().unwrap().clone();
    missing.depth = None;
    let p = a.predict(&missing).unwrap();
    assert_eq!(p.dynamic.to_bits(), missing.evidence.inputs[0].to_bits());
    assert_eq!(p.calibrated.to_bits(), missing.evidence.inputs[0].to_bits());
    assert_eq!(p.weight, 0.);
    let p = a.predict(&rows[300]).unwrap();
    assert!((0.0..=1.).contains(&p.dynamic));
}

#[test]
fn label_free_dynamic_inference_matches_offline_and_preserves_fallback_bits() {
    let rows = [
        "correction_fit",
        "correction_select",
        "correction_calibrate",
    ]
    .into_iter()
    .enumerate()
    .flat_map(|(s, p)| {
        (0..100).map(move |i| row(600_000 + (s as i64 * 200 + i) * 600_000, p, i % 2 == 0))
    })
    .collect::<Vec<_>>();
    let model = fit_family(&rows, "trade_range_depth").unwrap();
    let r = &rows[25];
    let expected = model.predict(r).unwrap();
    let actual = model
        .predict_dynamic(&r.evidence.inputs, r.depth.as_ref(), None)
        .unwrap();
    assert_eq!(expected.dynamic.to_bits(), actual.probability.to_bits());
    assert_eq!(expected.weight.to_bits(), actual.weight.to_bits());
    let missing = model
        .predict_dynamic(&r.evidence.inputs, None, Some("PARTIAL".into()))
        .unwrap();
    assert_eq!(
        missing.probability.to_bits(),
        r.evidence.inputs[0].to_bits()
    );
    assert_eq!(missing.weight, 0.);
    assert_eq!(missing.rejection.as_deref(), Some("PARTIAL"));
    assert!(model.predict_dynamic(&[], None, None).is_err());
}

#[test]
#[ignore = "Requires the user's immutable fold_06 research artifacts; never fits a model"]
fn selected_frozen_fold_label_free_golden_parity() {
    use trading_research::historical_dynamic_enhancement::{FittedFamily, Scored};
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../artifacts/research/historical_dynamic_enhancement_20261005_v2/fold_06");
    let path = root.join("trade_range_depth.json");
    assert_eq!(
        trading_infra::archive::hash_file(&path).unwrap(),
        "6c636a3829fa80fe7dede71b3d233213de8826c65514b31a6fd454e631ca8790"
    );
    let model: FittedFamily = serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
    assert_eq!(model.family, "trade_range_depth");
    let rows: Vec<PreparedRow> =
        serde_json::from_slice(&std::fs::read(root.join("prepared.json")).unwrap()).unwrap();
    let scores: Vec<Scored> =
        serde_json::from_slice(&std::fs::read(root.join("predictions.json")).unwrap()).unwrap();
    let by_id: std::collections::BTreeMap<_, _> = scores.iter().map(|s| (&s.event_id, s)).collect();
    let mut n = 0;
    for row in rows.iter().filter(|r| r.evidence.partition == "test") {
        let expected = &by_id[&row.evidence.event_id].variants["trade_range_depth"];
        let actual = model
            .predict_dynamic(
                &row.evidence.inputs,
                row.depth.as_ref(),
                row.depth_rejection.clone(),
            )
            .unwrap();
        assert_eq!(
            actual.probability.to_bits(),
            expected.dynamic.to_bits(),
            "{}",
            row.evidence.event_id
        );
        assert_eq!(actual.weight.to_bits(), expected.weight.to_bits());
        assert_eq!(actual.eligible, expected.eligible);
        n += 1;
    }
    assert_eq!(n, scores.len());
    assert!(n > 100);
    eprintln!("Frozen fold_06 golden parity: {n} test windows, exact probability/weight equality");
}
