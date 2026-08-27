use std::{hint::black_box, time::Instant};

use trading_runtime::{
    config::WallV2Config,
    liquidity_wall_v2::engine::{
        LiquidityWallV2Engine, LiquidityWallV2EnginePolicy, WallDepthFrameV2,
    },
};

const LEVELS_PER_SIDE: usize = 1_000;
const MEASURED_UPDATES: usize = 1_000;

fn frame(observed_at_ms: i64, update_id: u64, variant: usize) -> WallDepthFrameV2 {
    let mid_price = 65_000.0;
    let mut bids = Vec::with_capacity(LEVELS_PER_SIDE);
    let mut asks = Vec::with_capacity(LEVELS_PER_SIDE);
    for index in 0..LEVELS_PER_SIDE {
        let base_quantity = 0.02 + (index % 11) as f64 * 0.001;
        let bid_quantity = if index == 40 {
            8.0 + (variant % 3) as f64 * 0.01
        } else {
            base_quantity
        };
        let ask_quantity = if index == 73 { 7.5 } else { base_quantity };
        bids.push((mid_price - 0.1 * (index + 1) as f64, bid_quantity));
        asks.push((mid_price + 0.1 * (index + 1) as f64, ask_quantity));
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

fn percentile(sorted_ns: &[u128], percentile: f64) -> u128 {
    let index = ((sorted_ns.len() - 1) as f64 * percentile).ceil() as usize;
    sorted_ns[index]
}

fn main() -> anyhow::Result<()> {
    let policy = LiquidityWallV2EnginePolicy::from_config(&WallV2Config::default())?;
    let mut engine = LiquidityWallV2Engine::new(policy);
    for update in 0..50 {
        engine.observe_depth(frame(update * 100, update as u64 + 1, update as usize));
    }

    let mut elapsed_ns = Vec::with_capacity(MEASURED_UPDATES);
    for update in 0..MEASURED_UPDATES {
        let input = frame(5_000 + update as i64 * 100, update as u64 + 51, update);
        let started = Instant::now();
        engine.observe_depth(black_box(input));
        black_box(engine.snapshot(5_000 + update as i64 * 100));
        elapsed_ns.push(started.elapsed().as_nanos());
    }
    elapsed_ns.sort_unstable();
    let p50 = percentile(&elapsed_ns, 0.50);
    let p95 = percentile(&elapsed_ns, 0.95);
    let p99 = percentile(&elapsed_ns, 0.99);
    println!(
        "Wall V2 1000x2 incremental update | n={MEASURED_UPDATES} | p50={:.3}ms | p95={:.3}ms | p99={:.3}ms",
        p50 as f64 / 1_000_000.0,
        p95 as f64 / 1_000_000.0,
        p99 as f64 / 1_000_000.0,
    );
    anyhow::ensure!(
        p95 <= 10_000_000,
        "Wall V2 P95 exceeds 10ms: {:.3}ms",
        p95 as f64 / 1_000_000.0
    );
    anyhow::ensure!(
        p99 <= 25_000_000,
        "Wall V2 P99 exceeds 25ms: {:.3}ms",
        p99 as f64 / 1_000_000.0
    );
    Ok(())
}
