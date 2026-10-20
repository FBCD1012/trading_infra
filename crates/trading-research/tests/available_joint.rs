use trading_research::{
    available_joint::{AvailableModel, fit_available},
    available_joint_data::{AvailableRow, EvidenceTier, context_from_parts, merge_sources},
    joint_microstructure_rebuild::candidate_v3::JointInput,
    observable_depth_training::{DatasetRow, context_names, fit_trade},
};

fn rows() -> Vec<DatasetRow> {
    (0..260)
        .map(|i| {
            let mut context = vec![0.; context_names().len()];
            context[0] = 0.4;
            context[22] = if i % 2 == 0 { 0.8 } else { -0.8 };
            let start = 86400000 + i as i64 * 600000;
            DatasetRow {
                window_start_ms: start,
                target_ms: start + 600000,
                outcome: i % 2,
                base: 0.4,
                context,
                depth: None,
                depth_rejection: Some("NO_LOCAL_DEPTH".into()),
            }
        })
        .collect()
}

#[test]
fn canonical_context_preserves_phase_order_and_no_aggregate_slot() {
    let input = JointInput {
        window_start_ms: 600000,
        target_ms: 1200000,
        original_probability: 0.61,
        p2: 0.55,
        p3: 0.59,
        path: [2.; 9],
        path_phase120: [3.; 6],
    };
    let a = (0..27).map(f64::from).collect::<Vec<_>>();
    let b = (27..54).map(f64::from).collect::<Vec<_>>();
    let x = context_from_parts(&input, &a, &b).unwrap();
    assert_eq!(x.len(), 99);
    assert_eq!(&x[..3], &[0.61, 0.55, 0.59]);
    assert_eq!(&x[18..45], b);
    assert_eq!(&x[45..72], a);
    assert_eq!(&x[72..], &[27.; 27]);
    assert!(context_from_parts(&input, &a[..26], &b).is_err());
}

#[test]
fn missing_depth_does_not_drop_public_rows_and_local_precedence_is_fixed() {
    let r = rows();
    let public = |row| AvailableRow {
        source: EvidenceTier::PublicEventTime,
        row,
    };
    let local = |row| AvailableRow {
        source: EvidenceTier::LocalReceiptReplay,
        row,
    };
    let mut local_row = r[0].clone();
    local_row.base = 0.7;
    local_row.context[0] = 0.7;
    let (merged, overlap) = merge_sources(
        vec![public(r[0].clone()), public(r[1].clone())],
        vec![local(local_row)],
    )
    .unwrap();
    assert_eq!(merged.len(), 2);
    assert_eq!(merged[0].row.base, 0.7);
    assert_eq!(merged[1].row.depth, None);
    assert_eq!(overlap.len(), 1);
    assert!(merge_sources(vec![public(r[0].clone()), public(r[0].clone())], vec![]).is_err());
    let mut fabricated = r[0].clone();
    fabricated.depth = Some(vec![1.; 19]);
    fabricated.depth_rejection = None;
    assert!(merge_sources(vec![public(fabricated)], vec![]).is_err());
}

#[test]
fn trade_trains_without_depth_and_depth_shortage_does_not_block_bundle() {
    let r = rows();
    let gate = r[110].window_start_ms;
    let test = r[170].window_start_ms;
    let result = fit_available(&r, gate, test, "a".repeat(64)).unwrap();
    assert_eq!(result.report["continuous"]["status"], "INSUFFICIENT_DATA");
    let model: AvailableModel =
        serde_json::from_value(serde_json::to_value(&result.model).unwrap()).unwrap();
    let p = model
        .predict(&"a".repeat(64), test, 0.4, Some(&r[170].context), None)
        .unwrap();
    assert_eq!(p.route, "trade");
    assert!(p.weight > 0.);
    assert_ne!(p.probability, 0.4);
    let no_input = model
        .predict(&"a".repeat(64), test, 0.4123456789, None, None)
        .unwrap();
    assert_eq!(no_input.probability.to_bits(), 0.4123456789_f64.to_bits());
    assert_eq!(no_input.route, "original");
    assert!(
        model
            .predict(&"b".repeat(64), test, 0.4, None, None)
            .is_err()
    );
    let trade = fit_trade(&r, gate, test, "a".repeat(64)).unwrap();
    assert!(trade.model.is_trade());
    assert_eq!(trade.predictions.len(), 90);
    assert_eq!(
        serde_json::to_value(&trade.model).unwrap()["expert"]["width"],
        63
    );
}

#[test]
fn heldout_labels_cannot_change_trade_or_continuous_weights() {
    let mut r = rows();
    let gate = r[110].window_start_ms;
    let test = r[170].window_start_ms;
    for row in &mut r {
        let mut d = vec![0.; 19];
        d[0] = 7.43;
        d[13] = row.context[22];
        row.depth = Some(d);
        row.depth_rejection = None;
    }
    let a = fit_available(&r, gate, test, "a".repeat(64)).unwrap();
    assert_eq!(a.report["continuous"]["status"], "FITTED");
    let p = a
        .model
        .predict(
            &"a".repeat(64),
            test,
            0.4,
            Some(&r[170].context),
            r[170].depth.as_deref(),
        )
        .unwrap();
    assert_eq!(p.route, "continuous");
    for row in r.iter_mut().skip(170) {
        row.outcome = 1 - row.outcome;
    }
    let b = fit_available(&r, gate, test, "a".repeat(64)).unwrap();
    assert_eq!(
        serde_json::to_value(a.model).unwrap(),
        serde_json::to_value(b.model).unwrap()
    );
}

#[test]
fn incompatible_response_columns_cannot_enter_cross_source_trade_fit_or_gate() {
    let mut r = rows();
    let gate = r[110].window_start_ms;
    let test = r[170].window_start_ms;
    let a = fit_trade(&r, gate, test, "a".repeat(64)).unwrap();
    for (i, row) in r.iter_mut().enumerate() {
        for phase in [18, 45, 72] {
            for horizon in [0, 9, 18] {
                for field in 5..9 {
                    row.context[phase + horizon + field] = (i * 17 + field) as f64;
                }
            }
        }
    }
    let b = fit_trade(&r, gate, test, "a".repeat(64)).unwrap();
    assert_eq!(
        serde_json::to_value(a.model).unwrap(),
        serde_json::to_value(b.model).unwrap()
    );
    assert_eq!(
        serde_json::to_value(a.predictions).unwrap(),
        serde_json::to_value(b.predictions).unwrap()
    );
}

#[test]
fn source_run_never_overwrites_an_existing_directory() {
    use std::path::Path;
    use trading_research::available_joint_research::{RunInputs, run};
    let p = Path::new(".");
    let args = RunInputs {
        raw: p,
        base: p,
        local: p,
        aggregate_roots: vec![],
        output: p,
    };
    assert!(
        run(&args)
            .unwrap_err()
            .to_string()
            .contains("IMMUTABLE_OUTPUT_EXISTS")
    );
}

#[test]
#[ignore = "requires local frozen base and public RAW fixture"]
fn real_public_reconstruction_never_uses_excursion_labels() {
    use std::{fs, path::Path};
    use trading_research::{
        available_joint_data::reconstruct_public, historical_walkforward::RawWindow,
        observable_depth_dataset::MatchingBase,
    };
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../artifacts/research");
    let dir = root.join("three_month_raw_trade_v1_20261002/2026-09-16_2026-09-22");
    let windows = fs::read_to_string(dir.join("windows.jsonl")).unwrap();
    let mut raw: RawWindow = serde_json::from_str(windows.lines().next().unwrap()).unwrap();
    let flows = fs::read_to_string(dir.join("trade_inputs.jsonl")).unwrap();
    let flow: serde_json::Value = serde_json::from_str(flows.lines().next().unwrap()).unwrap();
    let a: Vec<f64> = serde_json::from_value(flow["phase120"].clone()).unwrap();
    let b: Vec<f64> = serde_json::from_value(flow["phase180"].clone()).unwrap();
    let base =
        MatchingBase::load(&root.join("three_month_current_joint_20261002_v1/fold_06")).unwrap();
    let first = reconstruct_public(&raw, &a, &b, &base).unwrap();
    raw.m2_up_bps = 1e6;
    raw.m3_up_bps = 1e6;
    raw.m2_down_bps = 1e6;
    raw.m3_down_bps = 1e6;
    raw.actual_up = !raw.actual_up;
    let second = reconstruct_public(&raw, &a, &b, &base).unwrap();
    assert_eq!(first.row.context, second.row.context);
    assert_eq!(first.row.base.to_bits(), second.row.base.to_bits());
    assert_ne!(first.row.outcome, second.row.outcome);
}
