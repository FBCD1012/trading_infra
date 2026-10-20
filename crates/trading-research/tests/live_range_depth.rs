use trading_core::range_depth::{RangeDepthV1, SnapshotDepthCoverageV1};
use trading_research::{
    historical_dynamic_enhancement::{DepthPoint, range_features},
    live_range_depth::{ReceivedRangeDepth, project_range_depth},
};

fn observation(t: i64, id: u64, bid: f64) -> ReceivedRangeDepth {
    ReceivedRangeDepth {
        received_at_ms: t,
        generated_at_ms: t - 1,
        source_schema: "liquidity_api_snapshot.v2".into(),
        symbol: "BTCUSDT".into(),
        source_run_id: Some("producer".into()),
        run_id: "run".into(),
        config_hash: "config".into(),
        depth_sequence_continuous: true,
        depth_age_ms: Some(1),
        depth: Some(
            RangeDepthV1::from_book(
                id,
                t - 2,
                t - 3,
                Some(SnapshotDepthCoverageV1 {
                    snapshot_update_id: 1,
                    bid_floor_price: 98.0,
                    ask_ceiling_price: 102.0,
                }),
                [(99.99, bid), (99.0, bid), (98.0, bid)],
                [(100.01, 1.0), (101.0, 1.0), (102.0, 1.0)],
            )
            .unwrap(),
        ),
    }
}
fn rows() -> Vec<ReceivedRangeDepth> {
    vec![
        observation(600_000, 2, 1.0),
        observation(720_000, 3, 2.0),
        observation(780_000, 4, 3.0),
    ]
}

#[test]
fn frozen_expert_receives_qualified_range_only_and_rejects_wrong_family() {
    use trading_research::historical_dynamic_enhancement::{EvidenceRow, PreparedRow, fit_family};
    use trading_research::live_range_depth::predict_received_range;
    let live = rows();
    let depth = project_range_depth(&live, 600_000, "BTCUSDT", 1000).unwrap();
    let train = [
        "correction_fit",
        "correction_select",
        "correction_calibrate",
    ]
    .into_iter()
    .flat_map(|part| {
        (0..100).map({
            let depth = depth.clone();
            move |i| PreparedRow {
                evidence: EvidenceRow {
                    event_id: format!("{part}:{i}"),
                    window_start_ms: 600_000,
                    target_settlement_ms: 1200_000,
                    fold: 0,
                    partition: part.into(),
                    base_selected_through_ms: 0,
                    joint_selected_through_ms: 0,
                    inputs: vec![0.55; 103],
                    actual_up: i % 2 == 0,
                },
                depth: Some(depth.clone()),
                depth_rejection: None,
            }
        })
    })
    .collect::<Vec<_>>();
    let model = fit_family(&train, "trade_range_depth").unwrap();
    let p = predict_received_range(
        &model,
        &train[0].evidence.inputs,
        &live,
        600_000,
        "BTCUSDT",
        1000,
    )
    .unwrap();
    assert!(p.eligible);
    let mut partial = live.clone();
    partial[2].depth.as_mut().unwrap().bands[2]
        .bid
        .coverage_complete = false;
    let p = predict_received_range(
        &model,
        &train[0].evidence.inputs,
        &partial,
        600_000,
        "BTCUSDT",
        1000,
    )
    .unwrap();
    assert!(!p.eligible);
    assert_eq!(p.probability.to_bits(), 0.55f64.to_bits());
    assert_eq!(p.rejection.as_deref(), Some("RANGE_DEPTH_PARTIAL"));
    let mut wrong = model;
    wrong.family = "trade".into();
    assert!(
        predict_received_range(
            &wrong,
            &train[0].evidence.inputs,
            &live,
            600_000,
            "BTCUSDT",
            1000
        )
        .is_err()
    );
}

#[test]
fn live_projection_matches_historical_twelve_feature_math_exactly() {
    let live = rows();
    let points = live
        .iter()
        .map(|o| {
            let d = o.depth.as_ref().unwrap();
            DepthPoint {
                time_ms: d.exchange_event_at_ms,
                bid: d.bands.map(|b| b.bid.notional_usdt),
                ask: d.bands.map(|b| b.ask.notional_usdt),
            }
        })
        .collect::<Vec<_>>();
    assert_eq!(
        project_range_depth(&live, 600_000, "BTCUSDT", 1000).unwrap(),
        range_features(&points, 600_000).unwrap()
    );
}

#[test]
fn future_received_frames_cannot_rewrite_frozen_phase_features() {
    let mut live = rows();
    let before = project_range_depth(&live, 600_000, "BTCUSDT", 1000).unwrap();
    let mut late = observation(780_001, 5, 100.0);
    late.depth.as_mut().unwrap().exchange_event_at_ms = 779_900;
    live.push(late);
    assert_eq!(
        project_range_depth(&live, 600_000, "BTCUSDT", 1000).unwrap(),
        before
    );
}

#[test]
fn exchange_timestamp_cannot_reselect_later_receipt_into_an_earlier_phase() {
    let mut live = rows();
    let expected_values = project_range_depth(&live, 600_000, "BTCUSDT", 1000)
        .unwrap()
        .values;
    live[2].depth.as_mut().unwrap().exchange_event_at_ms = 720_000;
    let actual = project_range_depth(&live, 600_000, "BTCUSDT", 60_000).unwrap();
    assert_eq!(actual.observed_at_ms, [599_997, 719_997, 720_000]);
    assert_eq!(actual.values, expected_values);
}

#[test]
fn already_aged_api_snapshot_is_not_aged_twice() {
    let mut live = rows();
    let o = &mut live[2];
    o.generated_at_ms = 779_499;
    let d = o.depth.as_mut().unwrap();
    d.received_at_ms = 779_489;
    d.exchange_event_at_ms = 779_488;
    o.depth_age_ms = Some(510); // aged by the service at API response, not at generation
    assert!(project_range_depth(&live, 600_000, "BTCUSDT", 1000).is_ok());
}

#[test]
fn latest_partial_or_missing_frame_cannot_fall_back_to_earlier_good_depth() {
    for missing in [true, false] {
        let mut live = rows();
        let mut bad = live.last().unwrap().clone();
        live.last_mut().unwrap().received_at_ms -= 1;
        if missing {
            bad.depth = None;
        } else {
            bad.depth.as_mut().unwrap().bands[2].bid.coverage_complete = false;
        }
        live.push(bad);
        assert!(project_range_depth(&live, 600_000, "BTCUSDT", 1000).is_err());
    }
}

#[test]
fn ahead_exchange_clock_facts_remain_present_but_model_gate_stays_closed() {
    let mut live = rows();
    let o = &mut live[2];
    let before = o.depth.as_ref().unwrap();
    o.depth = RangeDepthV1::from_book(
        before.depth_update_id,
        before.received_at_ms,
        before.received_at_ms + 17,
        before.snapshot_coverage,
        [(99.99, 3.0), (99.0, 3.0), (98.0, 3.0)],
        [(100.01, 1.0), (101.0, 1.0), (102.0, 1.0)],
    );
    assert!(
        o.depth.is_some(),
        "factual clock evidence must survive construction"
    );
    assert_eq!(
        project_range_depth(&live, 600_000, "BTCUSDT", 1000)
            .unwrap_err()
            .to_string(),
        "RANGE_DEPTH_CLOCK"
    );
}

#[test]
fn saved_phase_diagnostics_report_clock_failures_hidden_by_partial_m0() {
    use trading_research::live_range_depth::recorded_phase_diagnostics;
    let mut live = rows();
    live[0].depth.as_mut().unwrap().bands[2]
        .bid
        .coverage_complete = false;
    for (o, offset) in live[1..].iter_mut().zip([10, 17]) {
        let d = o.depth.as_mut().unwrap();
        d.exchange_event_at_ms = d.received_at_ms + offset;
    }
    assert_eq!(
        project_range_depth(&live, 600000, "BTCUSDT", 60000)
            .unwrap_err()
            .to_string(),
        "RANGE_DEPTH_PARTIAL"
    );
    let row = serde_json::json!({"window_start_ms":600000,"phase_audit":live});
    let before = row.clone();
    let diagnostics = recorded_phase_diagnostics(&row);
    assert_eq!(
        diagnostics.iter().map(|d| d.phase).collect::<Vec<_>>(),
        ["M0", "M2", "M3"]
    );
    assert_eq!(
        diagnostics
            .iter()
            .map(|d| d.rejection.as_deref())
            .collect::<Vec<_>>(),
        [
            Some("RANGE_DEPTH_PARTIAL"),
            Some("RANGE_DEPTH_CLOCK"),
            Some("RANGE_DEPTH_CLOCK")
        ]
    );
    assert_eq!(
        diagnostics
            .iter()
            .map(|d| d.exchange_minus_received_ms)
            .collect::<Vec<_>>(),
        [Some(-1), Some(10), Some(17)]
    );
    assert_eq!(row, before);
}

#[test]
fn phase_diagnostics_do_not_fabricate_legacy_evidence_or_hide_invalid_records() {
    use trading_research::live_range_depth::recorded_phase_diagnostics;
    assert!(recorded_phase_diagnostics(&serde_json::json!({"window_start_ms":600000})).is_empty());
    let row = serde_json::json!({"window_start_ms":600000,"phase_audit":[null,{},rows()[2]]});
    let d = recorded_phase_diagnostics(&row);
    assert_eq!(d[0].rejection.as_deref(), Some("RANGE_DEPTH_MISSING_PHASE"));
    assert_eq!(d[1].rejection.as_deref(), Some("RANGE_PHASE_AUDIT_INVALID"));
    assert_eq!(d[2].rejection, None);
    assert_eq!(d[0].exchange_minus_received_ms, None);
}

#[test]
fn source_changes_sequence_gaps_stale_and_impossible_clocks_fail_closed() {
    for case in 0..12 {
        let mut live = rows();
        let o = live.last_mut().unwrap();
        match case {
            0 => o.run_id = "new".into(),
            1 => o.config_hash = "new".into(),
            2 => o.symbol = "ETHUSDT".into(),
            3 => o.depth_sequence_continuous = false,
            4 => o.depth_age_ms = Some(1001),
            5 => o.generated_at_ms = o.received_at_ms + 1,
            6 => o.depth.as_mut().unwrap().exchange_event_at_ms -= 2000,
            7 => {
                o.depth
                    .as_mut()
                    .unwrap()
                    .snapshot_coverage
                    .as_mut()
                    .unwrap()
                    .snapshot_update_id = 2
            }
            8 => o.depth.as_mut().unwrap().bands[0].bid.notional_usdt = f64::NAN,
            9 => o.depth.as_mut().unwrap().bands[2].radius_bps = 50,
            10 => {
                o.depth
                    .as_mut()
                    .unwrap()
                    .snapshot_coverage
                    .as_mut()
                    .unwrap()
                    .bid_floor_price = 99.5
            }
            _ => o.depth.as_mut().unwrap().depth_update_id = 2,
        }
        assert!(
            project_range_depth(&live, 600_000, "BTCUSDT", 1000).is_err(),
            "case {case}"
        );
    }
    assert!(project_range_depth(&rows()[1..], 600_000, "BTCUSDT", 1000).is_err());
    assert!(project_range_depth(&rows(), 600_000, "BTCUSDT", -1).is_err());
}
