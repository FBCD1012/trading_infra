use serde::Serialize;

use crate::liquidity::{
    domain::types::MultiWindowFlowState, service::contracts::LiquidityApiSnapshotV1,
};
use trading_core::liquidity_wall_v2::{LiquidityApiSnapshotV2, WallInterpretationV2};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub(super) enum PreStrategyMarketState {
    Unavailable,
    Normal,
    Shock,
    Absorption,
    Vacuum,
    Exhausted,
    SpoofChurn,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub(super) struct PreStrategyMarketContext {
    pub state: PreStrategyMarketState,
    pub reason: &'static str,
}

pub(super) fn classify_pre_strategy_market_state(
    snapshot: &LiquidityApiSnapshotV1,
    wall_v2: Option<&LiquidityApiSnapshotV2>,
) -> PreStrategyMarketContext {
    let payload = &snapshot.snapshot;
    let map = &payload.liquidity_map;
    let Some(monitor) = map.monitor.as_ref().or(payload.monitor.as_ref()) else {
        return unavailable();
    };
    if !matches!(
        map.orderbook_status,
        crate::liquidity::domain::types::OrderBookStatus::Ready
    ) {
        return unavailable();
    }
    let flow = monitor.trade_flow.as_ref();
    if flow.is_none() {
        return unavailable();
    }
    if flow.is_some_and(|flow| {
        flow.flow_windows.iter().any(|window| {
            matches!(window.window_secs, 10 | 30)
                && window
                    .price_change_bps
                    .is_some_and(|value| value.abs() >= 5.0)
                && window.aggressor_imbalance >= 0.55
        })
    }) {
        return PreStrategyMarketContext {
            state: PreStrategyMarketState::Shock,
            reason: "短窗口价格冲击与主动流同时放大",
        };
    }
    if monitor.depth_bands.iter().any(|band| {
        band.bid_change_pct_30s.is_some_and(|value| value <= -15.0)
            || band.ask_change_pct_30s.is_some_and(|value| value <= -15.0)
    }) {
        return PreStrategyMarketContext {
            state: PreStrategyMarketState::Vacuum,
            reason: "盘口一侧多档快速变薄",
        };
    }
    if flow.is_some_and(|flow| {
        matches!(
            flow.multi_window_flow_state,
            MultiWindowFlowState::AbsorbedFlow | MultiWindowFlowState::AbsorptionConfirmed
        )
    }) || wall_v2.is_some_and(|snapshot| {
        snapshot.ready_for_wall_consumers()
            && snapshot.walls.iter().any(|wall| {
                wall.confirms_liquidity_for_downstream()
                    && matches!(
                        wall.interpretation,
                        WallInterpretationV2::AbsorbingLiquidity
                            | WallInterpretationV2::PossibleIceberg
                    )
            })
    }) {
        return PreStrategyMarketContext {
            state: PreStrategyMarketState::Absorption,
            reason: "主动流未推动价格且出现承接/补回",
        };
    }
    if flow.is_some_and(|flow| {
        matches!(
            flow.multi_window_flow_state,
            MultiWindowFlowState::ExhaustedContinuation | MultiWindowFlowState::LateChaseRisk
        )
    }) {
        return PreStrategyMarketContext {
            state: PreStrategyMarketState::Exhausted,
            reason: "主动流延续性衰竭或已经追尾",
        };
    }
    if wall_v2.is_some_and(|snapshot| {
        snapshot.ready_for_wall_consumers()
            && snapshot
                .walls
                .iter()
                .any(|wall| wall.vetoes_liquidity_for_downstream())
    }) {
        return PreStrategyMarketContext {
            state: PreStrategyMarketState::SpoofChurn,
            reason: "可疑短命墙/挂撤 churn",
        };
    }
    PreStrategyMarketContext {
        state: PreStrategyMarketState::Normal,
        reason: "盘口没有触发突变标签",
    }
}

fn unavailable() -> PreStrategyMarketContext {
    PreStrategyMarketContext {
        state: PreStrategyMarketState::Unavailable,
        reason: "盘口或主动成交上下文不可用",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn states_are_serializable_for_research_rows() {
        assert_eq!(
            serde_json::to_string(&PreStrategyMarketState::Shock).unwrap(),
            "\"Shock\""
        );
    }
}
