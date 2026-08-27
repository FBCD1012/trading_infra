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
