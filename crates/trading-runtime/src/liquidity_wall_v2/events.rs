use trading_core::liquidity_wall_v2::{
    LiquidityApiEventV2, LiquidityApiSnapshotV2, WallLifecycleEventV2,
};

/// Project only recorded state/interpretation transitions. Missing walls after a
/// reconnect do not imply withdrawal and therefore never create an event.
pub fn project_lifecycle_events(
    previous: &LiquidityApiSnapshotV2,
    next: &LiquidityApiSnapshotV2,
    symbol: &str,
) -> Vec<LiquidityApiEventV2> {
    let mut previous_by_id = std::collections::HashMap::with_capacity(previous.walls.len());
    for wall in &previous.walls {
        previous_by_id.entry(wall.wall_id.as_str()).or_insert(wall);
    }
    next.walls
        .iter()
        .filter_map(|wall| {
            let old = previous_by_id.get(wall.wall_id.as_str()).copied();
            old.is_none_or(|value| {
                value.state != wall.state
                    || value.interpretation != wall.interpretation
                    || value
                        .book_presence
                        .as_ref()
                        .map(|p| (p.visible, p.qualified_as_wall))
                        != wall
                            .book_presence
                            .as_ref()
                            .map(|p| (p.visible, p.qualified_as_wall))
            })
            .then(|| LiquidityApiEventV2 {
                schema_version: "liquidity_api_event.v2".into(),
                generated_at: next.generated_at,
                symbol: symbol.into(),
                event: WallLifecycleEventV2 {
                    event_id: format!(
                        "{}:{}:{:?}:{:?}",
                        wall.wall_id, wall.last_depth_update_id, wall.state, wall.interpretation
                    ),
                    observed_at: wall.observed_at,
                    wall_id: wall.wall_id.clone(),
                    previous_state: old.map(|value| value.state),
                    current_state: wall.state,
                    previous_interpretation: old.map(|value| value.interpretation),
                    current_interpretation: wall.interpretation,
                    evidence: wall.evidence.clone(),
                    observation: wall.clone(),
                },
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use trading_core::liquidity_wall_v2::{WallInterpretationV2, WallLifecycleStateV2};

    use crate::{
        config::WallV2Config,
        liquidity_wall_v2::engine::{
            LiquidityWallV2Engine, LiquidityWallV2EnginePolicy, WallDepthFrameV2,
        },
    };

    use super::project_lifecycle_events;

    fn frame(at_ms: i64, update_id: u64) -> WallDepthFrameV2 {
        let bids = (0..30)
            .map(|index| {
                (
                    99.99 - index as f64 * 0.01,
                    if index == 4 { 2_000.0 } else { 10.0 },
                )
            })
            .collect();
        let asks = (0..30)
            .map(|index| (100.01 + index as f64 * 0.01, 10.0))
            .collect();
        WallDepthFrameV2 {
            observed_at_ms: at_ms,
            update_id,
            mid_price: 100.0,
            bids,
            asks,
            depth_sequence_continuous: true,
            depth_age_ms: 0,
            book_ticker_age_ms: 0,
            agg_trade_age_ms: 0,
            agg_trade_stream_healthy: true,
        }
    }

    fn snapshot() -> trading_core::liquidity_wall_v2::LiquidityApiSnapshotV2 {
        let policy = LiquidityWallV2EnginePolicy::from_config(&WallV2Config::default()).unwrap();
        let mut engine = LiquidityWallV2Engine::new(policy);
        engine.observe_depth(frame(1_000, 1));
        engine
            .snapshot(1_000)
            .to_api_snapshot("BTCUSDT", "run", "hash", false, 1_000)
    }

    #[test]
    fn qualification_change_is_archived_even_without_a_lifecycle_state_change() {
        let previous = snapshot();
        let mut next = previous.clone();
        next.walls[0]
            .book_presence
            .as_mut()
            .unwrap()
            .qualified_as_wall = false;
        next.walls[0].last_depth_update_id += 1;
        let events = project_lifecycle_events(&previous, &next, "BTCUSDT");
        assert_eq!(events.len(), 1);
        assert!(
            !events[0]
                .event
                .observation
                .book_presence
                .as_ref()
                .unwrap()
                .qualified_as_wall
        );
        assert!(project_lifecycle_events(&next, &next, "BTCUSDT").is_empty());
    }

    #[test]
    fn lifecycle_projection_is_deterministic_and_suppresses_duplicate_snapshots() {
        let next = snapshot();
        let mut previous = next.clone();
        previous.walls.clear();
        let first = project_lifecycle_events(&previous, &next, "BTCUSDT");
        let repeated = project_lifecycle_events(&next, &next, "BTCUSDT");
        assert_eq!(first.len(), 1);
        assert!(repeated.is_empty());
        assert_eq!(
            serde_json::to_vec(&first).unwrap(),
            serde_json::to_vec(&project_lifecycle_events(&previous, &next, "BTCUSDT")).unwrap()
        );
    }

    #[test]
    fn real_state_changes_have_unique_ids_and_reconnect_clear_emits_no_false_withdrawal() {
        let first_snapshot = snapshot();
        let mut empty = first_snapshot.clone();
        empty.walls.clear();
        empty.depth_sequence_continuous = false;
        let first = project_lifecycle_events(&empty, &first_snapshot, "BTCUSDT");

        let mut changed = first_snapshot.clone();
        changed.walls[0].state = WallLifecycleStateV2::Executing;
        changed.walls[0].interpretation = WallInterpretationV2::AbsorbingLiquidity;
        changed.walls[0].last_depth_update_id += 1;
        let second = project_lifecycle_events(&first_snapshot, &changed, "BTCUSDT");
        let ids = first
            .iter()
            .chain(&second)
            .map(|event| event.event.event_id.as_str())
            .collect::<HashSet<_>>();
        assert_eq!(first.len(), 1);
        assert_eq!(second.len(), 1);
        assert_eq!(ids.len(), 2);

        let after_reconnect = project_lifecycle_events(&changed, &empty, "BTCUSDT");
        assert!(after_reconnect.is_empty());
    }
}
