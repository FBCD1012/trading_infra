use trading_runtime::{
    config::WallV2Config,
    liquidity_wall_v2::engine::{
        LiquidityWallV2Engine, LiquidityWallV2EnginePolicy, WallDepthFrameV2,
    },
};

fn frame(observed_at_ms: i64, update_id: u64) -> WallDepthFrameV2 {
    let mid_price = 65_000.0;
    let mut bids = Vec::with_capacity(1_000);
    let mut asks = Vec::with_capacity(1_000);
    for index in 0..1_000 {
        let quantity = 0.02 + (index % 11) as f64 * 0.001;
        bids.push((
            mid_price - 0.1 * (index + 1) as f64,
            if index == 40 { 8.0 } else { quantity },
        ));
        asks.push((
            mid_price + 0.1 * (index + 1) as f64,
            if index == 73 { 7.5 } else { quantity },
        ));
    }
    WallDepthFrameV2 {
        observed_at_ms,
        update_id,
        mid_price,
        bids,
        asks,
        depth_sequence_continuous: true,
        depth_age_ms: 0,
        book_ticker_age_ms: 0,
        agg_trade_age_ms: 0,
        agg_trade_stream_healthy: true,
    }
}

fn replay_bytes() -> Vec<u8> {
    let policy = LiquidityWallV2EnginePolicy::from_config(&WallV2Config::default()).unwrap();
    let mut engine = LiquidityWallV2Engine::new(policy);
    for update in 1..=4 {
        engine.observe_depth(frame(update * 1_000, update as u64));
    }
    serde_json::to_vec(&engine.snapshot(4_000).to_api_snapshot(
        "BTCUSDT",
        "deterministic-replay",
        "sha256:fixture",
        false,
        4_000,
    ))
    .unwrap()
}

#[test]
fn thousand_level_replay_is_byte_deterministic() {
    let first = replay_bytes();
    let second = replay_bytes();
    assert_eq!(first, second);
    assert!(!first.is_empty());
}

#[test]
fn local_clock_epoch_preserves_hidden_regression_gap_and_reset_barriers() {
    use trading_core::range_depth::SnapshotDepthCoverageV1;
    for case in [
        "skew",
        "event_regression",
        "receipt_regression",
        "processing_stale",
        "processing_stale_event",
        "receipt_gap",
        "stale_event",
        "invalid_event",
        "gap",
        "invalidate",
        "reconnect",
    ] {
        let policy = LiquidityWallV2EnginePolicy::from_config(&WallV2Config::default()).unwrap();
        let mut engine = LiquidityWallV2Engine::new(policy);
        let first = frame(10000, 2);
        let c = Some(SnapshotDepthCoverageV1 {
            snapshot_update_id: 1,
            bid_floor_price: first.bids.last().unwrap().0,
            ask_ceiling_price: first.asks.last().unwrap().0,
        });
        engine.observe_depth_with_coverage_at(first, 10010, Some(9990), c);
        let mut middle = frame(10100, 3);
        let mut event = 10090;
        match case {
            "skew" => event = 10101,
            "event_regression" => event = 9989,
            "receipt_regression" => middle.observed_at_ms = 9999,
            "receipt_gap" => {
                middle.observed_at_ms = 12001;
                event = 11991;
            }
            "stale_event" => {
                middle.observed_at_ms = 13000;
                event = 10999;
            }
            "invalid_event" => event = 0,
            "gap" => middle.depth_sequence_continuous = false,
            "invalidate" => engine.invalidate_sequence(10050),
            "reconnect" => engine.reset_after_reconnect(10050),
            "processing_stale" | "processing_stale_event" => {}
            _ => unreachable!(),
        }
        let mut checked = middle.observed_at_ms + 10;
        if case == "processing_stale" {
            checked = middle.observed_at_ms + 2001;
            event = middle.observed_at_ms + 1; // event age exactly 2000; only local age is stale
        }
        if case == "processing_stale_event" {
            middle.observed_at_ms = 12000;
            event = 10001;
            checked = 12010;
        }
        engine.observe_depth_with_coverage_at(middle, checked, Some(event), c);
        if case == "processing_stale" {
            let immediate = engine
                .snapshot(checked)
                .to_api_snapshot("BTCUSDT", "run", "config", false, checked);
            assert!(
                immediate
                    .adaptive_depth
                    .unwrap()
                    .local_clock
                    .unwrap()
                    .quality_epoch
                    > 0,
                "local receipt age must invalidate before any recovery gap can hide the missing check"
            );
        }
        // Poll misses the problematic middle frame and sees only recovery.
        let recovered_at = checked + 100;
        engine.observe_depth_with_coverage_at(
            frame(recovered_at, 4),
            recovered_at + 10,
            Some(recovered_at - 10),
            c,
        );
        let depth = engine
            .snapshot(recovered_at + 10)
            .to_api_snapshot("BTCUSDT", "run", "config", false, recovered_at + 10)
            .adaptive_depth
            .unwrap();
        let clock = depth.local_clock.unwrap();
        if case == "skew" {
            assert_eq!(clock.quality_epoch, 0);
            assert_eq!(depth.quality_epoch, 1, "legacy epoch unchanged");
            assert_eq!(clock.ahead_count, 1);
            let pair = clock.last_ahead.unwrap();
            assert_eq!(
                (pair.received_at_ms, pair.exchange_event_at_ms),
                (10100, 10101)
            );
        } else {
            assert!(clock.quality_epoch > 0, "{case}");
        }
    }
}

#[test]
fn certified_range_depth_publishes_without_changing_wall_or_near_book_facts() {
    use trading_core::range_depth::SnapshotDepthCoverageV1;
    let policy = LiquidityWallV2EnginePolicy::from_config(&WallV2Config::default()).unwrap();
    let mut baseline = LiquidityWallV2Engine::new(policy.clone());
    let mut enriched = LiquidityWallV2Engine::new(policy);
    let f = frame(1_000, 2);
    let c = SnapshotDepthCoverageV1 {
        snapshot_update_id: 1,
        bid_floor_price: f.bids.last().unwrap().0,
        ask_ceiling_price: f.asks.last().unwrap().0,
    };
    baseline.observe_depth_at(f.clone(), 1_010);
    enriched.observe_depth_with_coverage_at(f, 1_010, Some(990), Some(c));
    let plain = baseline
        .snapshot(1_010)
        .to_api_snapshot("BTCUSDT", "run", "config", false, 1_010);
    let mut full = enriched
        .snapshot(1_010)
        .to_api_snapshot("BTCUSDT", "run", "config", false, 1_010);
    let round_trip: trading_core::liquidity_wall_v2::LiquidityApiSnapshotV2 =
        serde_json::from_slice(&serde_json::to_vec(&full).unwrap()).unwrap();
    assert_eq!(round_trip, full);
    let facts = serde_json::to_value(&full).unwrap();
    assert_eq!(
        facts["adaptive_depth"]["continuous"]["schema_version"],
        "continuous_certified_depth.v1"
    );
    assert!(
        !facts["adaptive_depth"]["continuous"]["bids"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    assert!(
        facts["adaptive_depth"].is_object(),
        "adaptive facts must reach the HTTP snapshot"
    );
    let depth = full.aggregate_depth.take().unwrap();
    assert_eq!(depth.depth_update_id, 2);
    assert_eq!(depth.received_at_ms, 1_000);
    assert_eq!(depth.exchange_event_at_ms, 990);
    assert_eq!(depth.bands.map(|b| b.radius_bps), [20, 100, 200]);
    assert!(
        depth
            .bands
            .iter()
            .all(|b| !b.bid.coverage_complete && !b.ask.coverage_complete)
    );
    // Compare legacy wall/near-book facts after removing only the new evidence.
    let mut comparable = serde_json::to_value(&full).unwrap();
    comparable.as_object_mut().unwrap().remove("adaptive_depth");
    assert_eq!(serde_json::to_value(&plain).unwrap(), comparable);
    let old_json = serde_json::to_value(&plain).unwrap();
    assert!(old_json.get("aggregate_depth").is_none());
    assert_eq!(
        serde_json::from_value::<trading_core::liquidity_wall_v2::LiquidityApiSnapshotV2>(old_json)
            .unwrap(),
        plain
    );
    enriched.invalidate_sequence(1_020);
    assert!(enriched.snapshot(1_020).aggregate_depth.is_none());
    assert!(
        serde_json::to_value(
            enriched
                .snapshot(1_020)
                .to_api_snapshot("BTCUSDT", "run", "config", false, 1020)
        )
        .unwrap()
        .get("adaptive_depth")
        .is_none()
    );
    enriched.observe_depth_with_coverage_at(frame(1_030, 3), 1_030, Some(1_030), Some(c));
    assert!(enriched.snapshot(1_030).aggregate_depth.is_some());
    enriched.reset_after_reconnect(1_040);
    assert!(enriched.snapshot(1_040).aggregate_depth.is_none());
    enriched.observe_depth_with_coverage_at(frame(1_050, 4), 1_050, None, Some(c));
    assert!(enriched.snapshot(1_050).aggregate_depth.is_none());
}

#[test]
fn reconnect_discards_old_walls_without_emitting_a_false_withdrawal_snapshot() {
    let policy = LiquidityWallV2EnginePolicy::from_config(&WallV2Config::default()).unwrap();
    let mut engine = LiquidityWallV2Engine::new(policy);
    engine.observe_depth(frame(1_000, 1));
    assert!(!engine.snapshot(1_000).walls.is_empty());

    engine.reset_after_reconnect(1_100);
    let reset = engine.snapshot(1_100);
    assert!(reset.walls.is_empty());
    assert!(!reset.depth_sequence_continuous);
    assert_eq!(reset.pending_attributions, 0);
}

#[test]
fn adaptive_quality_epoch_survives_an_unobserved_bad_clock_frame() {
    use trading_core::range_depth::SnapshotDepthCoverageV1;
    let policy = LiquidityWallV2EnginePolicy::from_config(&WallV2Config::default()).unwrap();
    let mut engine = LiquidityWallV2Engine::new(policy);
    let f = frame(1000, 2);
    let c = SnapshotDepthCoverageV1 {
        snapshot_update_id: 1,
        bid_floor_price: f.bids.last().unwrap().0,
        ask_ceiling_price: f.asks.last().unwrap().0,
    };
    engine.observe_depth_with_coverage_at(f, 1010, Some(990), Some(c));
    let value = |e: &LiquidityWallV2Engine, at| {
        serde_json::to_value(
            e.snapshot(at)
                .to_api_snapshot("BTCUSDT", "run", "config", false, at),
        )
        .unwrap()
    };
    let before = value(&engine, 1010)["adaptive_depth"]["quality_epoch"].clone();
    engine.observe_depth_with_coverage_at(frame(1100, 3), 1110, Some(1105), Some(c));
    engine.observe_depth_with_coverage_at(frame(1200, 4), 1210, Some(1190), Some(c));
    let after = value(&engine, 1210)["adaptive_depth"]["quality_epoch"].clone();
    assert_ne!(
        before, after,
        "the consumer may not poll the bad intermediate frame"
    );
}
