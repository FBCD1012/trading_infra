//! Independent reconstruction from the saved exact price ledger, not the projector.
use serde_json::Value;
use std::{collections::BTreeMap, fs, path::Path};
use trading_research::{
    observable_depth_training::DatasetRow, raw_joint_model::sha,
    wall_candidate_replay::ReplayedRangeResult,
};

#[test]
#[ignore = "requires local immutable continuous-depth reconstruction artifact"]
fn continuous_bundle_recomputes_from_actual_prices_without_a_ladder() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../artifacts/research");
    let dir = root.join("continuous_depth_enhancement_20261006_v1");
    let read = |n: &str| fs::read(dir.join(n)).unwrap();
    let report: Value = serde_json::from_slice(&read("report.json")).unwrap();
    let protocol: Value = serde_json::from_slice(&read("protocol.json")).unwrap();
    assert_eq!(
        protocol["feature_protocol"],
        "joint_continuous_depth_features.v1"
    );
    assert!(protocol.get("radii_bps").is_none());
    assert_eq!(report["future_oos"], false);
    for (name, hash) in report["hashes"].as_object().unwrap() {
        assert_eq!(
            sha(&dir.join(format!("{name}.json"))).unwrap(),
            hash.as_str().unwrap()
        );
    }
    let rows: Vec<DatasetRow> = serde_json::from_slice(&read("dataset.json")).unwrap();
    let old: Vec<DatasetRow> = serde_json::from_slice(
        &fs::read(root.join("observable_depth_enhancement_20261005_v1/dataset.json")).unwrap(),
    )
    .unwrap();
    let phases: Vec<ReplayedRangeResult> =
        serde_json::from_slice(&read("phase_ledger.json")).unwrap();
    let by_cut = phases
        .iter()
        .map(|p| (p.cutoff_ms, p))
        .collect::<BTreeMap<_, _>>();
    let reproduced =
        trading_research::adaptive_near_research::prepare_continuous_rows(&old, &phases).unwrap();
    assert_eq!(rows.len(), old.len());
    let mut non_ladder = 0;
    for ((row, original), repro) in rows.iter().zip(&old).zip(&reproduced) {
        assert_eq!(row.window_start_ms, original.window_start_ms);
        assert_eq!(row.target_ms, original.target_ms);
        assert_eq!(row.base.to_bits(), original.base.to_bits());
        assert_eq!(row.context, original.context);
        assert_eq!(row.outcome, original.outcome);
        assert_eq!(row.depth_rejection, repro.depth_rejection);
        assert_eq!(row.depth.is_some(), repro.depth.is_some());
        let Some(x) = &row.depth else { continue };
        let depths = [0, 120000, 180000].map(|offset| {
            by_cut[&(row.window_start_ms + offset)]
                .evidence
                .as_ref()
                .unwrap()
                .adaptive
                .as_ref()
                .unwrap()
        });
        let radius = depths
            .iter()
            .map(|d| {
                let m = d.reference_mid_price;
                let c = d.snapshot_coverage.unwrap();
                (((m - c.bid_floor_price) / m * 10000.).min((c.ask_ceiling_price - m) / m * 10000.))
                    .max(0.)
            })
            .fold(f64::INFINITY, f64::min);
        assert_eq!(radius.to_bits(), x[0].to_bits());
        if !trading_core::adaptive_depth::RADII_BPS.contains(&radius) {
            non_ladder += 1;
        }
        let mut expected = vec![radius];
        for d in depths {
            let evidence = d.continuous.as_ref().unwrap();
            let mut sums = [0_f64; 2];
            let mut counts = [0_f64; 2];
            for (side, levels) in [&evidence.bids, &evidence.asks].into_iter().enumerate() {
                for &[p, q] in levels {
                    let distance = if side == 0 {
                        (d.reference_mid_price - p) / d.reference_mid_price * 10000.
                    } else {
                        (p - d.reference_mid_price) / d.reference_mid_price * 10000.
                    };
                    if distance <= radius {
                        sums[side] += p * q;
                        counts[side] += 1.;
                    }
                }
            }
            expected.extend([
                sums[0].ln_1p(),
                sums[1].ln_1p(),
                (sums[0] - sums[1]) / (sums[0] + sums[1]),
                counts[0].ln_1p(),
                counts[1].ln_1p(),
            ]);
        }
        for i in 0..3 {
            expected.push(expected[11 + i] - expected[6 + i]);
        }
        assert_eq!(x.len(), expected.len());
        for (a, b) in x.iter().zip(&expected) {
            assert!((a - b).abs() < 1e-12);
        }
    }
    assert!(
        non_ladder > 0,
        "continuous implementation must not collapse back to ladder"
    );
    if report["training"]["status"] == "INSUFFICIENT_DATA" {
        assert!(!dir.join("model.json").exists());
    }
}
