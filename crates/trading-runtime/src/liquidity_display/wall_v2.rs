use std::fmt::Write;

use super::*;
use crate::liquidity_signals::confirmed_wall_observations;
use chrono::Local;
use trading_core::liquidity_wall_v2::*;

/// Live wall presentation uses V2 facts only; it cannot initialize or classify walls.
pub fn format_wall_v2_frame(snapshot: &LiquidityApiSnapshotV2) -> String {
    let confirmed = confirmed_wall_observations(snapshot);
    let state = if snapshot.ready_for_wall_consumers() {
        "READY"
    } else if !snapshot.depth_sequence_continuous {
        "Unavailable（序列未就绪/数据不可用）"
    } else {
        "WARMING/Unavailable（预热未完成或数据失效）"
    };
    let mut out = format!(
        "{} 流动性墙 V2 | 采样={} | RESEARCH ONLY | NO TRADE\n[墙引擎] {} | 当前确认墙={} | 待归因={}\n[数据年龄] depth={} | bookTicker={} | aggTrade={}\n[可信覆盖] 买侧={:.3}bps | 卖侧={:.3}bps | 拓扑采样={}\n[记录] {} | 可用空间={} | 错误={}\n[版本] run={} | config={}\n",
        snapshot.symbol,
        snapshot
            .generated_at
            .with_timezone(&Local)
            .format("%H:%M:%S%.3f"),
        state,
        confirmed.len(),
        snapshot.pending_attributions,
        age(snapshot.depth_age_ms),
        age(snapshot.book_ticker_age_ms),
        age(snapshot.agg_trade_age_ms),
        snapshot.trustworthy_bid_coverage_bps,
        snapshot.trustworthy_ask_coverage_bps,
        snapshot
            .topology_observed_at
            .map(|at| at.with_timezone(&Local).format("%H:%M:%S%.3f").to_string())
            .unwrap_or_else(|| "尚无".into()),
        if snapshot.persistence_paused_low_disk {
            "低空间暂停（不影响盘口/结算）"
        } else {
            "未报告低空间暂停；是否实际写入以采集健康为准"
        },
        snapshot
            .persistence_available_bytes
            .map(|bytes| format!("{:.2}GiB", bytes as f64 / 1073741824.0))
            .unwrap_or_else(|| "未知".into()),
        snapshot.persistence_last_error.as_deref().unwrap_or("无"),
        snapshot.run_id,
        snapshot.config_hash,
    );
    if !confirmed.is_empty() {
        let _ = writeln!(
            out,
            "[当前确认墙] {}（流动性事实，不是买卖指令）",
            confirmed
                .iter()
                .map(|wall| wall.wall_id.as_str())
                .collect::<Vec<_>>()
                .join(" | ")
        );
    }
    out.push_str("[非等距盘口区间]\n");
    for segment in snapshot.bid_segments.iter().chain(&snapshot.ask_segments) {
        let _ = writeln!(
            out,
            "{} {:.3}–{:.3}bps | 价格={:.2}→{:.2} | {}档 | 数量={:.4} | 金额={:.2}USDT | 本侧占比={:.2}% | 边界={:?}",
            side(segment.side),
            segment.inner_bps,
            segment.outer_bps,
            segment.inner_price,
            segment.outer_price,
            segment.level_count,
            segment.quantity,
            segment.notional_usdt,
            100.0 * segment.side_notional_share,
            segment.boundary_reasons
        );
    }
    if snapshot.bid_segments.is_empty() && snapshot.ask_segments.is_empty() {
        out.push_str("尚无可信拓扑，不外推盘口深度\n");
    }
    out.push_str("[墙事实与证据]\n");
    if snapshot.walls.is_empty() {
        out.push_str("当前无可展示墙；不等于已证实没有墙\n");
    }
    for wall in &snapshot.walls {
        let _ = writeln!(out, "{}", format_wall(wall));
    }
    out
}

pub fn format_wall_v2_event(event: &LiquidityApiEventV2) -> String {
    format!(
        "[墙状态变化] {} | {} | id={} | {}→{}\n{}",
        event.symbol,
        event
            .event
            .observed_at
            .with_timezone(&Local)
            .format("%H:%M:%S%.3f"),
        event.event.event_id,
        event.event.previous_state.map(lifecycle).unwrap_or("首次"),
        lifecycle(event.event.current_state),
        format_wall(&event.event.observation)
    )
}

/// Retain non-wall market facts without importing old HIGH/pinned wall rendering.
pub fn format_liquidity_market_context(
    snapshot: &trading_core::liquidity_engine::LiquidityEngineSnapshot,
) -> String {
    format!(
        "[市场采样] {} {} | 最新价={:.2} | 买一/卖一={}\n[成交流]\n{}\n",
        snapshot.symbol,
        snapshot
            .generated_at
            .with_timezone(&Local)
            .format("%H:%M:%S%.3f"),
        snapshot.map.current_price,
        format_best_bid_ask(snapshot.map.orderbook_summary.as_ref()),
        format_trade_flow_section(&snapshot.map)
    )
}

fn format_wall(wall: &WallObservationV2) -> String {
    format!(
        "{} {} | {} | {} | 价格={:.2}→{:.2}\n  距离 初始={:.3}/当前={:.3}/最近={:.3}bps | 数量={:.4}/峰值={:.4} | 金额={:.2}USDT\n  规模 本侧={:.2}% / 区段={:.2}% / 邻域中位数={:.2}倍 / 排名={}\n  成交={:.4} | 估计撤单={:.4} | 补回={:.4} | 新增={:.4}\n  新鲜={} | 序列连续={} | 归因={} | depth={}→{} | aggTrade={:?}→{:?}\n  证据={}",
        side(wall.side),
        wall.wall_id,
        lifecycle(wall.state),
        interpretation(wall.interpretation),
        wall.inner_price,
        wall.outer_price,
        wall.initial_distance_bps,
        wall.current_distance_bps,
        wall.minimum_distance_bps,
        wall.current_quantity,
        wall.peak_quantity,
        wall.current_notional_usdt,
        wall.side_notional_share * 100.0,
        wall.segment_notional_share * 100.0,
        wall.local_median_multiple,
        wall.side_notional_rank,
        wall.matched_trade_quantity,
        wall.estimated_cancelled_quantity,
        wall.refilled_quantity,
        wall.added_quantity,
        wall.sources_fresh,
        wall.depth_sequence_continuous,
        if wall.attribution_pending {
            "等待迟到成交"
        } else {
            "无待处理（是否可判断见状态/证据）"
        },
        wall.first_depth_update_id,
        wall.last_depth_update_id,
        wall.first_aggregate_trade_id,
        wall.last_aggregate_trade_id,
        wall.evidence
            .iter()
            .copied()
            .map(evidence)
            .collect::<Vec<_>>()
            .join("；")
    )
}

fn side(side: LiquiditySide) -> &'static str {
    match side {
        LiquiditySide::Below => "买侧",
        LiquiditySide::Above => "卖侧",
    }
}
fn age(value: Option<i64>) -> String {
    value
        .map(|v| format!("{v}ms"))
        .unwrap_or_else(|| "缺失".into())
}
fn lifecycle(state: WallLifecycleStateV2) -> &'static str {
    match state {
        WallLifecycleStateV2::Forming => "形成中",
        WallLifecycleStateV2::Standing => "驻留",
        WallLifecycleStateV2::Approached => "价格接近",
        WallLifecycleStateV2::Executing => "成交中",
        WallLifecycleStateV2::Refilling => "补回中",
        WallLifecycleStateV2::Withdrawn => "已撤走",
        WallLifecycleStateV2::Consumed => "已成交耗尽",
        WallLifecycleStateV2::Unresolved => "证据未决",
        WallLifecycleStateV2::Unavailable => "不可用",
    }
}
fn interpretation(value: WallInterpretationV2) -> &'static str {
    match value {
        WallInterpretationV2::Unclassified => "尚未分类",
        WallInterpretationV2::ConfirmedLiquidity => "已确认流动性",
        WallInterpretationV2::AbsorbingLiquidity => "吸收流动性",
        WallInterpretationV2::PossibleIceberg => "疑似冰山",
        WallInterpretationV2::SuspectedSpoof => "疑似假挂（非操纵定论）",
        WallInterpretationV2::Unresolved => "证据未决",
        WallInterpretationV2::Unavailable => "不可用",
    }
}
fn evidence(reason: WallEvidenceReasonV2) -> &'static str {
    use WallEvidenceReasonV2::*;
    match reason {
        RelativeSizeThresholdMet => "相对规模达标",
        InsufficientPeerLevels => "对照档位不足",
        ConsecutiveUpdatesMet => "连续更新达标",
        PriceApproachedWall => "价格接近墙体",
        PriceCrossedWall => "价格已穿墙",
        PriceStayedBeforeWall => "价格未穿墙",
        LifetimeWithinSpoofLimit => "生命周期在假挂时限内",
        MatchedExecutionAboveThreshold => "匹配成交达标",
        MatchedExecutionBelowSpoofLimit => "匹配成交低于假挂上限",
        CancellationAboveSpoofThreshold => "撤走比例达标",
        ApproachAboveSpoofThreshold => "接近幅度达标",
        AllRequiredFeedsFresh => "所需数据均新鲜",
        AttributionPending => "等待成交归因",
        AttributionComplete => "归因完成",
        RefillAboveThreshold => "补回达标",
        MultipleExecutionRefillCycles => "多轮成交补回",
        ExecutionRefillCycleObserved => "观察到成交补回",
        VisibleQuantityRestored => "显示数量恢复",
        PersistentAboveConfirmationThreshold => "持续时间达标",
        DepthSequenceGap => "深度序列缺口",
        SourceStale => "数据陈旧",
        SourceUnavailable => "数据源不可用",
        ReconnectedDuringLifecycle => "生命周期中发生重连",
        RemovalUnmatched => "减少量未能归因",
        InsufficientTrustworthyCoverage => "可信覆盖不足",
    }
}
