//! Current V2 confirmation projection, never a probability or trading decision.
use trading_core::liquidity_wall_v2::{
    LiquidityApiSnapshotV2, WallLifecycleStateV2, WallObservationV2,
};

/// Re-evaluate each snapshot; no pinned V1 state, fixed distance bands or scores.
pub fn confirmed_wall_observations(snapshot: &LiquidityApiSnapshotV2) -> Vec<&WallObservationV2> {
    if !snapshot.ready_for_wall_consumers() {
        return Vec::new();
    }
    snapshot
        .walls
        .iter()
        .filter(|wall| {
            wall.confirms_liquidity_for_downstream()
                && matches!(
                    wall.state,
                    WallLifecycleStateV2::Standing
                        | WallLifecycleStateV2::Approached
                        | WallLifecycleStateV2::Executing
                        | WallLifecycleStateV2::Refilling
                )
                && !snapshot.has_suspected_spoof(wall.side)
        })
        .collect()
}
