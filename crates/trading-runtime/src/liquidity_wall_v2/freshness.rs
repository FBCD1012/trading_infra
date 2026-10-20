use trading_core::liquidity_wall_v2::LiquidityApiSnapshotV2;

/// Age a cached response without changing the snapshot or source identities.
pub(crate) fn age_cached_snapshot(
    mut snapshot: LiquidityApiSnapshotV2,
    now_ms: i64,
    limit_ms: i64,
) -> LiquidityApiSnapshotV2 {
    let elapsed = now_ms.saturating_sub(snapshot.generated_at.timestamp_millis());
    for age in [
        &mut snapshot.depth_age_ms,
        &mut snapshot.book_ticker_age_ms,
        &mut snapshot.agg_trade_age_ms,
    ] {
        *age = if elapsed < 0 {
            None
        } else {
            age.map(|value| value.saturating_add(elapsed))
        };
    }
    if ![snapshot.depth_age_ms, snapshot.book_ticker_age_ms]
        .into_iter()
        .all(|age| age.is_some_and(|value| value >= 0 && value <= limit_ms))
    {
        invalidate_snapshot(&mut snapshot);
    }
    snapshot
}

pub(crate) fn invalidate_snapshot(snapshot: &mut LiquidityApiSnapshotV2) {
    snapshot.trade_input = None;
    snapshot.aggregate_depth = None;
    snapshot.warmed_up = false;
    for wall in &mut snapshot.walls {
        wall.sources_fresh = false;
        wall.state = trading_core::liquidity_wall_v2::WallLifecycleStateV2::Unavailable;
        wall.interpretation = trading_core::liquidity_wall_v2::WallInterpretationV2::Unavailable;
        wall.evidence = vec![trading_core::liquidity_wall_v2::WallEvidenceReasonV2::SourceStale];
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        config::WallV2Config,
        liquidity_wall_v2::engine::{LiquidityWallV2Engine, LiquidityWallV2EnginePolicy},
    };

    fn snapshot() -> LiquidityApiSnapshotV2 {
        let engine = LiquidityWallV2Engine::new(
            LiquidityWallV2EnginePolicy::from_config(&WallV2Config::default()).unwrap(),
        );
        let mut snapshot = engine
            .snapshot(1_000)
            .to_api_snapshot("BTCUSDT", "run", "hash", false, 1_000);
        snapshot.warmed_up = true;
        snapshot.depth_age_ms = Some(0);
        snapshot.book_ticker_age_ms = Some(0);
        snapshot
    }

    #[test]
    fn stale_cached_response_ages_facts_but_keeps_identity() {
        let original = snapshot();
        let aged = age_cached_snapshot(original.clone(), 3_000, 1_000);
        assert_eq!(aged.depth_age_ms, Some(2_000));
        assert!(!aged.warmed_up);
        assert_eq!(aged.generated_at, original.generated_at);
        assert_eq!(aged.run_id, original.run_id);
    }

    #[test]
    fn backward_query_clock_is_not_fresh_zero_age() {
        let aged = age_cached_snapshot(snapshot(), 999, 1_000);
        assert!(!aged.warmed_up);
        assert_eq!(aged.depth_age_ms, None);
    }

    #[test]
    fn invalidated_cached_generation_cannot_expose_certified_aggregate_depth() {
        let mut cached = snapshot();
        cached.aggregate_depth = trading_core::range_depth::RangeDepthV1::from_book(
            2,
            1_000,
            990,
            Some(trading_core::range_depth::SnapshotDepthCoverageV1 {
                snapshot_update_id: 1,
                bid_floor_price: 98.0,
                ask_ceiling_price: 102.0,
            }),
            [(99.99, 1.0), (98.0, 1.0)],
            [(100.01, 1.0), (102.0, 1.0)],
        );
        assert!(cached.aggregate_depth.is_some());
        invalidate_snapshot(&mut cached);
        assert!(cached.aggregate_depth.is_none());
    }
}
