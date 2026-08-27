use chrono::{DateTime, Local, Utc};

use crate::display_format::{
    compact_duration, compact_usdt, signed_compact_usdt, volume_profile_position,
};
use trading_core::liquidity_domain::{
    AbsorptionSignal, CurrentPriceSource, CvdTrend, DataConfidence, DepthPressure, LiquidityLevel,
    LiquidityMap, LiquiditySide, LiquiditySource, LiquidityStatus, LiquidityWallSnapshot,
    MonitorSnapshot, NeighborhoodBandProfile, OrderBookDepthLevel, OrderBookStatus,
    OrderBookSummary, PriceVolumeRelation, SpoofRisk, StructureLiquidityProfile, SweepRisk,
    WallEventSummary, WallPersistenceState, WallQuality,
};

mod flows;
mod levels;
mod structures;
mod wall_v2;
pub use wall_v2::{format_liquidity_market_context, format_wall_v2_event, format_wall_v2_frame};

use flows::*;
use levels::*;
use structures::*;

pub fn format_liquidity_map(symbol: &str, map: &LiquidityMap) -> String {
    format!(
        "{symbol} Liquidity Map\n\n最新成交价: {:.2}\n价格来源: {}\n买一/卖一: {}\n流动性状态: {}\n盘口状态: {}\n来源状态: {}\n{}\n{}\n当前区间:\n上沿: {}\n下沿: {}\n窗口开盘: {:.2}\n窗口高点: {}\n窗口低点: {}\n\n观察结论:\n{}\n\n上方结构位:\n{}\n\n下方结构位:\n{}\n\n上方卖单墙:\n{}\n\n下方买单墙:\n{}\n\n实时卖盘前5档:\n{}\n\n实时买盘前5档:\n{}\n\n结构位邻域画像:\n{}",
        map.current_price,
        format_price_source(map.current_price_source),
        format_best_bid_ask(map.orderbook_summary.as_ref()),
        format_liquidity_status(map.status),
        format_orderbook_status(map.orderbook_status),
        source_label(map),
        format_data_pipeline(),
        format_orderbook_summary(map.orderbook_summary.as_ref()),
        optional_price(map.range_high),
        optional_price(map.range_low),
        map.window_open,
        optional_price(map.window_high),
        optional_price(map.window_low),
        observation_label(map),
        format_structure_levels(&map.above),
        format_structure_levels(&map.below),
        format_wall_levels(&map.above, LiquiditySource::OrderBookAskWall),
        format_wall_levels(&map.below, LiquiditySource::OrderBookBidWall),
        format_depth_levels(
            map.orderbook_summary
                .as_ref()
                .map(|summary| &summary.top_asks)
        ),
        format_depth_levels(
            map.orderbook_summary
                .as_ref()
                .map(|summary| &summary.top_bids)
        ),
        format_structure_profiles(&map.structure_profiles),
    )
}

pub fn format_liquidity_watch_frame(
    symbol: &str,
    map: &LiquidityMap,
    refresh_ms: u64,
    refreshed_at: DateTime<Utc>,
    pinned_snapshot: Option<(&str, &LiquidityMap)>,
) -> String {
    if let Some((signal_message, snapshot_map)) = pinned_snapshot {
        let signal_section = format_pinned_signal_section(Some(signal_message));
        return format_high_snapshot_watch_frame(
            symbol,
            map,
            snapshot_map,
            refresh_ms,
            refreshed_at,
            &signal_section,
        );
    }
    let signal_section = String::new();

    format!(
        "{symbol} 盘口状态监控 | {} | 刷新={}ms\n{}【数据】\n数据可信度: {}  盘口状态: {}  流动性状态: {}\n结论: {}\n最新成交价={:.2}  来源={}  买一/卖一={}  点差={}  盘口age={}\n10秒变化={}  60秒变化={}\n【位置】\n区间={} - {}  窗口=开 {:.2} / 高 {} / 低 {}\n位置={}  距上沿={}  距下沿={}  窗口涨跌={}  阶段={}\n【成交流】\n{}\n【深度变化】\n{}\n【最近关键位】\n{}\n【墙事件】\n{}\n【状态】\n价格状态={}  流动性状态={}  风险状态={}\n",
        refreshed_at.with_timezone(&Local).format("%H:%M:%S"),
        refresh_ms,
        signal_section,
        map.monitor
            .as_ref()
            .map(|monitor| format_data_confidence(monitor.data_confidence))
            .unwrap_or("LOW"),
        format_orderbook_status_upper(map.orderbook_status),
        format_liquidity_status(map.status),
        observation_label(map),
        map.current_price,
        format_price_source(map.current_price_source),
        format_best_bid_ask(map.orderbook_summary.as_ref()),
        map.orderbook_summary
            .as_ref()
            .map(format_spread)
            .unwrap_or_else(|| "信号不足".to_string()),
        map.monitor
            .as_ref()
            .map(format_orderbook_age)
            .unwrap_or_else(|| "数据不足".to_string()),
        map.monitor
            .as_ref()
            .and_then(|monitor| monitor.trade_flow.as_ref())
            .and_then(|flow| flow.price_change_10s_bps)
            .map(|value| format!("{value:+.1}bps"))
            .unwrap_or_else(|| "信号不足".to_string()),
        map.monitor
            .as_ref()
            .and_then(|monitor| monitor.trade_flow.as_ref())
            .and_then(|flow| flow.price_change_60s_bps)
            .map(|value| format!("{value:+.1}bps"))
            .unwrap_or_else(|| "信号不足".to_string()),
        optional_price(map.range_low),
        optional_price(map.range_high),
        map.window_open,
        optional_price(map.window_high),
        optional_price(map.window_low),
        format_position_line(map),
        format_distance_option(map.range_high.map(|v| distance_bps(v, map.current_price))),
        format_distance_option(map.range_low.map(|v| distance_bps(v, map.current_price))),
        format_window_return(map),
        format_stage_label(map),
        format_trade_flow_section(map),
        format_depth_changes_section(map),
        format_recent_key_levels(map),
        format_wall_events(map),
        format_price_state(map),
        format_liquidity_state_line(map),
        format_risk_state(map),
    )
}

fn format_high_snapshot_watch_frame(
    symbol: &str,
    live_map: &LiquidityMap,
    snapshot_map: &LiquidityMap,
    refresh_ms: u64,
    refreshed_at: DateTime<Utc>,
    signal_section: &str,
) -> String {
    let confidence = live_map
        .monitor
        .as_ref()
        .map(|monitor| format_data_confidence(monitor.data_confidence))
        .unwrap_or("LOW");
    let age = live_map
        .monitor
        .as_ref()
        .map(format_orderbook_age)
        .unwrap_or_else(|| "数据不足".to_string());
    let live_state = if is_low_confidence(live_map) {
        "当前实时盘口低置信，画面继续保留上次 HIGH 详细快照；只等同类型 HIGH 再更新。"
    } else {
        "当前实时盘口仍可用，画面保持 HIGH 详细快照，等待同类型 HIGH 更新。"
    };

    format!(
        "{symbol} 盘口状态监控 | {} | 刷新={}ms\n{}【HIGH详细快照】\n快照价格={:.2}  来源={}  买一/卖一={}  点差={}\n【位置】\n区间={} - {}  窗口=开 {:.2} / 高 {} / 低 {}\n位置={}  距上沿={}  距下沿={}  窗口涨跌={}  阶段={}\n【成交流】\n{}\n【深度变化】\n{}\n【最近关键位】\n{}\n【墙事件】\n{}\n【当前盘口状态】\n可信度={}  盘口状态={}  流动性状态={}  盘口age={}\n{}\n实时最新价={:.2}  来源={}  买一/卖一={}\n",
        refreshed_at.with_timezone(&Local).format("%H:%M:%S"),
        refresh_ms,
        signal_section,
        snapshot_map.current_price,
        format_price_source(snapshot_map.current_price_source),
        format_best_bid_ask(snapshot_map.orderbook_summary.as_ref()),
        snapshot_map
            .orderbook_summary
            .as_ref()
            .map(format_spread)
            .unwrap_or_else(|| "信号不足".to_string()),
        optional_price(snapshot_map.range_low),
        optional_price(snapshot_map.range_high),
        snapshot_map.window_open,
        optional_price(snapshot_map.window_high),
        optional_price(snapshot_map.window_low),
        format_position_line(snapshot_map),
        format_distance_option(
            snapshot_map
                .range_high
                .map(|v| distance_bps(v, snapshot_map.current_price))
        ),
        format_distance_option(
            snapshot_map
                .range_low
                .map(|v| distance_bps(v, snapshot_map.current_price))
        ),
        format_window_return(snapshot_map),
        format_stage_label(snapshot_map),
        format_trade_flow_section(snapshot_map),
        format_depth_changes_section(snapshot_map),
        format_recent_key_levels(snapshot_map),
        format_wall_events(snapshot_map),
        confidence,
        format_orderbook_status_upper(live_map.orderbook_status),
        format_liquidity_status(live_map.status),
        age,
        live_state,
        live_map.current_price,
        format_price_source(live_map.current_price_source),
        format_best_bid_ask(live_map.orderbook_summary.as_ref()),
    )
}

fn is_low_confidence(map: &LiquidityMap) -> bool {
    map.monitor
        .as_ref()
        .map(|monitor| monitor.data_confidence == DataConfidence::Low)
        .unwrap_or(true)
}

fn format_price_source(source: CurrentPriceSource) -> &'static str {
    match source {
        CurrentPriceSource::AggTradeLast => "永续最新成交价(aggTrade)",
        CurrentPriceSource::ContinuousKlineLiveClose => "永续1m实时K线close",
        CurrentPriceSource::ContinuousKlineClosedClose => "永续1m已收K线close",
        CurrentPriceSource::Unavailable => "不可用",
    }
}

fn format_best_bid_ask(summary: Option<&OrderBookSummary>) -> String {
    let Some(summary) = summary else {
        return "N/A".to_string();
    };
    match (summary.best_bid, summary.best_ask) {
        (Some(bid), Some(ask)) => format!("{bid:.2} / {ask:.2}"),
        _ => "N/A".to_string(),
    }
}

fn format_pinned_signal_section(pinned_signal: Option<&str>) -> String {
    let Some(signal) = pinned_signal else {
        return String::new();
    };
    let signal = signal.replace("盘口=高可信", "历史快照盘口=HIGH");
    format!(
        "【历史HIGH固定快照 | 非当前执行级信号】\n注意: 本段来自上次 HIGH 快照，仅用于观察关键位；当前执行级以【当前盘口状态】为准。\n{signal}\n"
    )
}

fn source_label(map: &LiquidityMap) -> &'static str {
    match map.status {
        LiquidityStatus::Ready => "结构位 + 本地订单簿",
        LiquidityStatus::CandleOnly => "仅结构位",
        LiquidityStatus::WarmingUp => "预热中",
        LiquidityStatus::Unavailable => "不可用",
    }
}

fn format_data_pipeline() -> &'static str {
    "数据链路:\n- 结构位: Binance continuous kline closed candles -> range/window/swing/equal\n- 邻域流动性: /fapi/v1/depth snapshot + @depth@500ms diff -> 本地订单簿\n- 墙持续时间: 本地 wall state 文件累计最近连续存在时长\n"
}

fn format_data_confidence(confidence: DataConfidence) -> &'static str {
    match confidence {
        DataConfidence::High => "HIGH",
        DataConfidence::Medium => "MEDIUM",
        DataConfidence::Low => "LOW",
    }
}

fn format_orderbook_age(monitor: &MonitorSnapshot) -> String {
    let Some(age_ms) = monitor.orderbook_age_ms else {
        return "数据不足".to_string();
    };
    if age_ms <= 1_000 {
        format!("{age_ms}ms")
    } else {
        format!("{age_ms}ms (偏旧)")
    }
}

fn format_liquidity_status(status: LiquidityStatus) -> &'static str {
    match status {
        LiquidityStatus::Ready => "Ready",
        LiquidityStatus::CandleOnly => "CandleOnly",
        LiquidityStatus::WarmingUp => "WarmingUp",
        LiquidityStatus::Unavailable => "Unavailable",
    }
}

fn format_orderbook_status(status: OrderBookStatus) -> &'static str {
    match status {
        OrderBookStatus::Ready => "Ready",
        OrderBookStatus::Stale => "Stale",
        OrderBookStatus::Unavailable => "Unavailable",
    }
}

fn format_orderbook_status_upper(status: OrderBookStatus) -> &'static str {
    match status {
        OrderBookStatus::Ready => "READY",
        OrderBookStatus::Stale => "STALE",
        OrderBookStatus::Unavailable => "UNAVAILABLE",
    }
}

fn format_orderbook_summary(summary: Option<&OrderBookSummary>) -> String {
    let Some(summary) = summary else {
        return "订单簿摘要:\n- 当前不可用\n".to_string();
    };
    format!(
        "订单簿摘要:\nBest Bid: {}\nBest Ask: {}\nSpread: {}\n可见买单深度: {} / {}\n可见卖单深度: {} / {}\n可见买单档位: {}\n可见卖单档位: {}\n",
        optional_price(summary.best_bid),
        optional_price(summary.best_ask),
        format_spread(summary),
        format_btc(summary.visible_bid_quantity),
        format_notional(summary.visible_bid_notional_usdt),
        format_btc(summary.visible_ask_quantity),
        format_notional(summary.visible_ask_notional_usdt),
        summary.visible_bid_levels,
        summary.visible_ask_levels,
    )
}

fn observation_label(map: &LiquidityMap) -> &'static str {
    match map.status {
        LiquidityStatus::WarmingUp => "样本还在积累，先观察结构位，不看盘口墙。",
        LiquidityStatus::Unavailable => "K 线和盘口都不可用，当前面板无参考价值。",
        LiquidityStatus::CandleOnly => "当前只有结构位可用，盘口墙暂时不可依赖。",
        LiquidityStatus::Ready => {
            if nearest_above_distance(map) <= 10.0 || nearest_below_distance(map) <= 10.0 {
                "价格已经贴近关键流动性，重点盯假突破和撤墙。"
            } else {
                "当前离最近流动性还有一点空间，适合继续观察墙体变化。"
            }
        }
    }
}

fn range_position_label(map: &LiquidityMap) -> &'static str {
    let (Some(high), Some(low)) = (map.range_high, map.range_low) else {
        return "区间未形成";
    };
    let span = high - low;
    if span <= f64::EPSILON {
        return "区间压缩";
    }
    let position = (map.current_price - low) / span;
    if position >= 0.8 {
        "靠近上沿"
    } else if position <= 0.2 {
        "靠近下沿"
    } else {
        "区间中部"
    }
}

fn format_position_line(map: &LiquidityMap) -> String {
    range_position_label(map).to_string()
}

fn format_distance_option(distance: Option<f64>) -> String {
    distance
        .map(|value| format!("{value:.1}bps"))
        .unwrap_or_else(|| "N/A".to_string())
}

fn format_window_return(map: &LiquidityMap) -> String {
    if map.window_open <= 0.0 {
        return "N/A".to_string();
    }
    let ret_bps = (map.current_price / map.window_open - 1.0) * 10_000.0;
    format!("{ret_bps:+.1}bps")
}

fn format_stage_label(map: &LiquidityMap) -> &'static str {
    if nearest_above_distance(map) <= 10.0 || nearest_below_distance(map) <= 10.0 {
        "测试关键位"
    } else {
        "交易区间"
    }
}
