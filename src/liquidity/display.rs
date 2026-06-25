use chrono::{DateTime, Local, Utc};

use crate::liquidity::domain::types::{
    AbsorptionSignal, CurrentPriceSource, CvdTrend, DataConfidence, DepthPressure, LiquidityLevel,
    LiquidityMap, LiquiditySide, LiquiditySource, LiquidityStatus, LiquidityWallSnapshot,
    MonitorSnapshot, NeighborhoodBandProfile, OrderBookDepthLevel, OrderBookStatus,
    OrderBookSummary, PriceVolumeRelation, SpoofRisk, StructureLiquidityProfile, SweepRisk,
    WallEventSummary, WallPersistenceState, WallQuality,
};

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

fn format_recent_key_levels(map: &LiquidityMap) -> String {
    let above = format_key_level_side(map, LiquiditySide::Above, "上方关键位");
    let below = format_key_level_side(map, LiquiditySide::Below, "下方关键位");
    format!("{above}\n\n{below}")
}

fn format_key_level_side(map: &LiquidityMap, side: LiquiditySide, title: &str) -> String {
    let rows = map
        .structure_profiles
        .iter()
        .filter(|profile| profile.level_side == side)
        .take(2)
        .enumerate()
        .map(|(idx, profile)| format_key_level_row(idx + 1, profile, map))
        .collect::<Vec<_>>();

    if rows.is_empty() {
        format!("{title}:\n无")
    } else {
        format!("{title}:\n{}", rows.join("\n\n"))
    }
}

fn format_key_level_row(
    index: usize,
    profile: &StructureLiquidityProfile,
    map: &LiquidityMap,
) -> String {
    let mut lines = vec![format!(
        "{}. {:.2} | 距离={:.1}bps | 强度={} | {}",
        index,
        profile.level_price,
        profile.level_distance_bps,
        profile.level_strength,
        source_names(&profile.level_sources),
    )];

    if map.orderbook_status != OrderBookStatus::Ready {
        lines.push("   盘口冻结：邻域流动性与墙信息降权，仅保留结构位参考".to_string());
        return lines.join("\n");
    }

    if let Some(band_5) = profile
        .bands
        .iter()
        .find(|band| (band.band_bps - 5.0).abs() < 0.001)
    {
        let line = if let Some(band_10) = profile
            .bands
            .iter()
            .find(|band| (band.band_bps - 10.0).abs() < 0.001)
        {
            format!(
                "   5bps: {} | 10bps: {}",
                format_band_brief(profile.level_side, band_5),
                format_band_brief_compare(profile.level_side, band_10)
            )
        } else {
            format!("   5bps: {}", format_band_brief(profile.level_side, band_5))
        };
        lines.push(line);
    }
    if let Some(event) = matching_wall_event(map, profile) {
        lines.push(format!(
            "   墙判断: 吸收强度={} | 补单嫌疑={} | spoof风险={} | 成交确认={} | 结论={}",
            format_absorption_signal(event.absorption_signal),
            format_refill_suspicion(event),
            format_spoof_risk(event.spoof_risk),
            format_btc(event.trade_confirmation_qty),
            format_wall_quality_conclusion(event),
        ));
    }
    if let Some(note) = format_profile_note(profile) {
        lines.push(format!("   注意: {note}"));
    }
    if profile.bands.iter().all(|band| band_is_empty(band)) {
        lines.push("   邻域: 无明显可见流动性".to_string());
    }

    lines.join("\n")
}

fn matching_wall_event<'a>(
    map: &'a LiquidityMap,
    profile: &StructureLiquidityProfile,
) -> Option<&'a WallEventSummary> {
    let monitor = map.monitor.as_ref()?;
    monitor
        .wall_events
        .iter()
        .filter(|event| event.side == profile.level_side)
        .min_by(|a, b| {
            distance_bps(a.price, profile.level_price)
                .partial_cmp(&distance_bps(b.price, profile.level_price))
                .unwrap_or(std::cmp::Ordering::Equal)
        })
        .filter(|event| distance_bps(event.price, profile.level_price) <= 10.0)
}

fn format_band_brief(side: LiquiditySide, band: &NeighborhoodBandProfile) -> String {
    let (qty, notional, label) = match side {
        LiquiditySide::Above => (band.visible_ask_qty, band.visible_ask_notional_usdt, "卖盘"),
        LiquiditySide::Below => (band.visible_bid_qty, band.visible_bid_notional_usdt, "买盘"),
    };
    if normalize_zero(notional, 0.005) <= 0.0 {
        return "无明显同侧挂单".to_string();
    }
    format!(
        "{label}={} / {}",
        format_btc(qty),
        format_notional(notional)
    )
}

fn format_band_brief_compare(side: LiquiditySide, band: &NeighborhoodBandProfile) -> String {
    match side {
        LiquiditySide::Above => {
            if normalize_zero(band.visible_ask_notional_usdt, 0.005) <= 0.0
                && normalize_zero(band.visible_bid_notional_usdt, 0.005) <= 0.0
            {
                "无明显可见流动性".to_string()
            } else {
                format!(
                    "卖盘={} vs 买盘 {}",
                    format_btc(band.visible_ask_qty),
                    format_btc(band.visible_bid_qty)
                )
            }
        }
        LiquiditySide::Below => {
            if normalize_zero(band.visible_ask_notional_usdt, 0.005) <= 0.0
                && normalize_zero(band.visible_bid_notional_usdt, 0.005) <= 0.0
            {
                "无明显可见流动性".to_string()
            } else {
                format!(
                    "买盘={} vs 卖盘 {}",
                    format_btc(band.visible_bid_qty),
                    format_btc(band.visible_ask_qty)
                )
            }
        }
    }
}

fn format_profile_note(profile: &StructureLiquidityProfile) -> Option<String> {
    let wall = profile_primary_wall(profile)?;
    let wall_label = match wall.side {
        LiquiditySide::Above => "卖墙",
        LiquiditySide::Below => "买墙",
    };
    let persistence = if profile.wall_persistence_secs < 30 {
        "持续不足，不可靠"
    } else {
        "持续中"
    };
    Some(format!(
        "{:.0} 疑似大{}，持续={}s，{}",
        wall.price, wall_label, profile.wall_persistence_secs, persistence
    ))
}

fn profile_primary_wall(profile: &StructureLiquidityProfile) -> Option<&LiquidityWallSnapshot> {
    for band_bps in [5.0, 10.0, 3.0] {
        if let Some(band) = profile
            .bands
            .iter()
            .find(|band| (band.band_bps - band_bps).abs() < 0.001)
        {
            let wall = match profile.level_side {
                LiquiditySide::Above => band.largest_ask_wall.as_ref(),
                LiquiditySide::Below => band.largest_bid_wall.as_ref(),
            };
            if wall.is_some() {
                return wall;
            }
        }
    }
    None
}

fn format_wall_events(map: &LiquidityMap) -> String {
    if map.orderbook_status != OrderBookStatus::Ready {
        return "盘口已冻结，墙价位来自旧快照，当前不作为实时依据".to_string();
    }

    let Some(monitor) = map.monitor.as_ref() else {
        return "数据不足".to_string();
    };
    let mut events = Vec::new();
    for event in &monitor.wall_events {
        let wall_label = match event.side {
            LiquiditySide::Above => "卖墙",
            LiquiditySide::Below => "买墙",
        };
        let state = if event.reliable {
            "持续中"
        } else {
            "持续不足"
        };
        events.push(format!(
            "{:.0} {} {} | 质量={} | spoof={} | absorption={} | 持续={}s | 状态={} | 成交确认={} | 补回={:.0}% | 原因={}",
            event.price,
            wall_label,
            format_notional(event.notional_usdt),
            format_wall_quality(event.quality),
            format_spoof_risk(event.spoof_risk),
            format_absorption_signal(event.absorption_signal),
            event.persistence_secs,
            state,
            format_btc(event.trade_confirmation_qty),
            event.refill_ratio * 100.0,
            format_wall_quality_reasons(&event.reasons),
        ));
    }
    if events.is_empty() {
        "无明显墙事件".to_string()
    } else {
        events.into_iter().take(2).collect::<Vec<_>>().join("\n")
    }
}

fn format_wall_quality(quality: WallQuality) -> &'static str {
    match quality {
        WallQuality::Confirmed => "可信墙",
        WallQuality::SuspectSpoof => "可疑假挂单",
        WallQuality::Absorbing => "吸收墙",
        WallQuality::PossibleIceberg => "疑似冰山/补单",
        WallQuality::Weak => "弱墙",
    }
}

fn format_spoof_risk(risk: SpoofRisk) -> &'static str {
    match risk {
        SpoofRisk::Low => "低",
        SpoofRisk::Medium => "中",
        SpoofRisk::High => "高",
    }
}

fn format_absorption_signal(signal: AbsorptionSignal) -> &'static str {
    match signal {
        AbsorptionSignal::None => "无",
        AbsorptionSignal::Weak => "弱",
        AbsorptionSignal::Strong => "强",
    }
}

fn format_wall_quality_reasons(reasons: &[String]) -> String {
    if reasons.is_empty() {
        "无".to_string()
    } else {
        reasons
            .iter()
            .take(3)
            .cloned()
            .collect::<Vec<_>>()
            .join("/")
    }
}

fn format_refill_suspicion(event: &WallEventSummary) -> &'static str {
    match event.quality {
        WallQuality::PossibleIceberg => "高",
        WallQuality::Absorbing if event.refill_ratio >= 0.6 => "中",
        _ if event.refill_ratio >= 0.6 => "中",
        _ if event.refill_ratio > 0.2 => "低",
        _ => "无",
    }
}

fn format_wall_quality_conclusion(event: &WallEventSummary) -> &'static str {
    match event.quality {
        WallQuality::Confirmed => "可信墙，压制/承接有效性更高",
        WallQuality::Absorbing => "真实承接/压制更可信",
        WallQuality::PossibleIceberg => "有补单嫌疑，像隐藏流动性代理",
        WallQuality::SuspectSpoof => "更像展示墙，不能单独信",
        WallQuality::Weak => "参考价值有限，先看结构位",
    }
}

fn format_price_state(map: &LiquidityMap) -> &'static str {
    if nearest_above_distance(map) <= 10.0 {
        "测试上沿"
    } else if nearest_below_distance(map) <= 10.0 {
        "测试下沿"
    } else {
        "区间内部"
    }
}

fn format_liquidity_state_line(map: &LiquidityMap) -> &'static str {
    let Some(monitor) = map.monitor.as_ref() else {
        return "数据不足";
    };
    match monitor.depth_pressure {
        DepthPressure::BuyStrengthening => "买盘增强 / 卖盘减弱",
        DepthPressure::SellStrengthening => "卖盘增强 / 买盘减弱",
        DepthPressure::Mixed => match map.orderbook_status {
            OrderBookStatus::Stale => "盘口 stale，动态厚度降权",
            OrderBookStatus::Unavailable => "盘口不可用，仅看结构位",
            OrderBookStatus::Ready => "深度变化分化",
        },
        DepthPressure::Unavailable => match map.orderbook_status {
            OrderBookStatus::Stale => "盘口 stale，动态厚度降权",
            OrderBookStatus::Unavailable => "盘口不可用，仅看结构位",
            OrderBookStatus::Ready => "静态厚度可见，动态变化不足",
        },
    }
}

fn format_risk_state(map: &LiquidityMap) -> &'static str {
    if nearest_above_distance(map) <= 10.0 || nearest_below_distance(map) <= 10.0 {
        "观察假突破"
    } else {
        "继续观察"
    }
}

fn format_trade_flow_section(map: &LiquidityMap) -> String {
    if map.orderbook_status != OrderBookStatus::Ready {
        return "盘口冻结中，成交流仍在更新，但不与冻结盘口联动解读。".to_string();
    }

    let Some(flow) = map
        .monitor
        .as_ref()
        .and_then(|monitor| monitor.trade_flow.as_ref())
    else {
        return "数据不足，暂不判定成交流。".to_string();
    };
    let volume_profile = map
        .monitor
        .as_ref()
        .map(format_tick_volume_profiles)
        .unwrap_or_else(|| "VP=暂无".to_string());
    format!(
        "10秒：主动买={}  主动卖={}  净流={}\n60秒：主动买={}  主动卖={}  净流={}\nCVD={}  价量关系={}\n清算流={}\n{}",
        format_btc(flow.window_10s.aggressive_buy_qty),
        format_btc(flow.window_10s.aggressive_sell_qty),
        format_signed_btc(flow.window_10s.net_qty),
        format_btc(flow.window_60s.aggressive_buy_qty),
        format_btc(flow.window_60s.aggressive_sell_qty),
        format_signed_btc(flow.window_60s.net_qty),
        format_cvd_trend(flow.cvd_trend),
        format_price_volume_relation(flow.price_volume_relation),
        map.monitor
            .as_ref()
            .and_then(|monitor| monitor.liquidation_flow.as_ref())
            .map(format_liquidation_flow)
            .unwrap_or_else(|| "暂无".to_string()),
        volume_profile,
    )
}

fn format_tick_volume_profile(
    profile: &crate::liquidity::domain::types::TickVolumeProfileSnapshot,
) -> String {
    format!(
        "VP({})：POC={} VA={}~{} delta={}  上HVN={} 下HVN={} 上LVN={} 下LVN={}  位置={}",
        volume_profile_window_label(profile),
        optional_price(profile.poc_price),
        optional_price(profile.value_area_low),
        optional_price(profile.value_area_high),
        format_signed_btc(profile.delta_volume),
        format_volume_node(profile.nearest_upper_hvn.as_ref()),
        format_volume_node(profile.nearest_lower_hvn.as_ref()),
        format_volume_node(profile.nearest_upper_lvn.as_ref()),
        format_volume_node(profile.nearest_lower_lvn.as_ref()),
        format_volume_profile_position(profile.current_position),
    )
}

fn volume_profile_window_label(
    profile: &crate::liquidity::domain::types::TickVolumeProfileSnapshot,
) -> String {
    let base = match profile.window_secs {
        600 => "10m",
        3_600 => "1h",
        14_400 => "4h",
        86_400 => "24h",
        _ => "VP",
    };
    if profile.coverage_secs + 60 < profile.window_secs {
        format!(
            "{base}/覆盖{}",
            format_profile_duration(profile.coverage_secs)
        )
    } else {
        base.to_string()
    }
}

fn format_profile_duration(seconds: u64) -> String {
    if seconds >= 3_600 {
        format!("{:.1}h", seconds as f64 / 3_600.0)
    } else {
        format!("{}m", seconds / 60)
    }
}

fn format_tick_volume_profiles(
    monitor: &crate::liquidity::domain::types::MonitorSnapshot,
) -> String {
    if !monitor.volume_profiles.is_empty() {
        return monitor
            .volume_profiles
            .iter()
            .map(format_tick_volume_profile)
            .collect::<Vec<_>>()
            .join("\n");
    }
    monitor
        .tick_volume_profile
        .as_ref()
        .map(format_tick_volume_profile)
        .unwrap_or_else(|| "VP=暂无".to_string())
}

fn format_volume_node(node: Option<&crate::liquidity::domain::types::VolumeProfileNode>) -> String {
    node.map(|node| format!("{:.2}/{}", node.price, format_btc(node.volume)))
        .unwrap_or_else(|| "-".to_string())
}

fn format_volume_profile_position(
    position: crate::liquidity::domain::types::VolumeProfilePosition,
) -> &'static str {
    match position {
        crate::liquidity::domain::types::VolumeProfilePosition::BelowValueArea => "价值区下方",
        crate::liquidity::domain::types::VolumeProfilePosition::InsideValueArea => "价值区内",
        crate::liquidity::domain::types::VolumeProfilePosition::AboveValueArea => "价值区上方",
        crate::liquidity::domain::types::VolumeProfilePosition::Unknown => "未知",
    }
}

fn format_liquidation_flow(
    flow: &crate::liquidity::domain::types::LiquidationFlowSummary,
) -> String {
    let bias = if flow.window_10m.net_long_minus_short_usdt >= 75_000.0 {
        "支持偏空"
    } else if flow.window_10m.net_long_minus_short_usdt <= -75_000.0 {
        "支持偏多/警惕挤空"
    } else {
        "中性"
    };
    format!(
        "10m多爆={} 10m空爆={} net={} 事件={} 最大单={} 结论={}；5m多爆={} 5m空爆={}；last={} age={}ms",
        format_usdt(flow.window_10m.long_liq_usdt),
        format_usdt(flow.window_10m.short_liq_usdt),
        format_signed_usdt(flow.window_10m.net_long_minus_short_usdt),
        flow.window_10m.event_count,
        format_usdt(flow.largest_liq_usdt_10m),
        bias,
        format_usdt(flow.window_5m.long_liq_usdt),
        format_usdt(flow.window_5m.short_liq_usdt),
        flow.last_side.as_deref().unwrap_or("-"),
        flow.last_age_ms
            .map(|age| age.to_string())
            .unwrap_or_else(|| "-".to_string())
    )
}

fn format_usdt(value: f64) -> String {
    let abs = value.abs();
    if abs >= 1_000_000.0 {
        format!("{:.2}M", value / 1_000_000.0)
    } else if abs >= 1_000.0 {
        format!("{:.1}K", value / 1_000.0)
    } else {
        format!("{value:.0}")
    }
}

fn format_signed_usdt(value: f64) -> String {
    if value >= 0.0 {
        format!("+{}", format_usdt(value))
    } else {
        format!("-{}", format_usdt(value.abs()))
    }
}

fn format_depth_changes_section(map: &LiquidityMap) -> String {
    if map.orderbook_status != OrderBookStatus::Ready {
        return "盘口冻结，深度变化暂停展示，避免把旧快照当成实时盘口。".to_string();
    }

    let Some(monitor) = map.monitor.as_ref() else {
        return "数据不足，暂不判定深度变化。".to_string();
    };
    let band_5 = monitor
        .depth_bands
        .iter()
        .find(|band| (band.band_bps - 5.0).abs() < 0.001);
    let band_10 = monitor
        .depth_bands
        .iter()
        .find(|band| (band.band_bps - 10.0).abs() < 0.001);
    match (band_5, band_10) {
        (Some(b5), Some(b10)) => format!(
            "5bps：买盘={}({})  卖盘={}({})\n10bps：买盘={}({})  卖盘={}({})\n状态={}",
            format_notional(b5.bid_notional_usdt),
            format_pct_change(b5.bid_change_pct_30s),
            format_notional(b5.ask_notional_usdt),
            format_pct_change(b5.ask_change_pct_30s),
            format_notional(b10.bid_notional_usdt),
            format_pct_change(b10.bid_change_pct_30s),
            format_notional(b10.ask_notional_usdt),
            format_pct_change(b10.ask_change_pct_30s),
            format_liquidity_state_line(map),
        ),
        _ => "数据不足，暂不判定深度变化。".to_string(),
    }
}

fn format_signed_btc(value: f64) -> String {
    format!("{value:+.3} BTC")
}

fn format_cvd_trend(trend: CvdTrend) -> &'static str {
    match trend {
        CvdTrend::Up => "上行",
        CvdTrend::Down => "下行",
        CvdTrend::Flat => "走平",
        CvdTrend::Unavailable => "暂不判定",
    }
}

fn format_price_volume_relation(relation: PriceVolumeRelation) -> &'static str {
    match relation {
        PriceVolumeRelation::Consistent => "一致",
        PriceVolumeRelation::Divergent => "背离",
        PriceVolumeRelation::Unavailable => "暂不判定",
    }
}

fn format_pct_change(change: Option<f64>) -> String {
    match change {
        Some(value) => format!("{value:+.0}%"),
        None => "信号不足".to_string(),
    }
}

fn distance_bps(target: f64, current: f64) -> f64 {
    if current.abs() < f64::EPSILON {
        0.0
    } else {
        ((target - current).abs() / current) * 10_000.0
    }
}

fn format_structure_levels(levels: &[LiquidityLevel]) -> String {
    let rows = levels
        .iter()
        .filter(|level| !is_wall(level))
        .map(format_level_row)
        .collect::<Vec<_>>();
    format_rows(rows)
}

fn format_wall_levels(levels: &[LiquidityLevel], wall_source: LiquiditySource) -> String {
    let rows = levels
        .iter()
        .filter(|level| level.source.contains(&wall_source))
        .map(format_level_row)
        .collect::<Vec<_>>();
    format_rows(rows)
}

fn format_depth_levels(levels: Option<&Vec<OrderBookDepthLevel>>) -> String {
    let Some(levels) = levels else {
        return "无".to_string();
    };
    let rows = levels
        .iter()
        .enumerate()
        .map(|(idx, level)| {
            format!(
                "{}. {:.2} qty={} notional={} distance={:.1}bps",
                idx + 1,
                level.price,
                format_btc(level.quantity),
                format_notional(level.notional_usdt),
                level.distance_bps,
            )
        })
        .collect::<Vec<_>>();
    format_rows(rows)
}

fn format_rows(rows: Vec<String>) -> String {
    if rows.is_empty() {
        "无".to_string()
    } else {
        rows.join("\n")
    }
}

fn format_structure_profiles(profiles: &[StructureLiquidityProfile]) -> String {
    if profiles.is_empty() {
        return "无".to_string();
    }
    profiles
        .iter()
        .map(format_structure_profile)
        .collect::<Vec<_>>()
        .join("\n\n")
}

fn format_structure_profile(profile: &StructureLiquidityProfile) -> String {
    let label = match profile.level_side {
        LiquiditySide::Above => "上方结构位",
        LiquiditySide::Below => "下方结构位",
    };
    let band_rows = if profile_has_visible_liquidity(profile) {
        profile
            .bands
            .iter()
            .map(format_band_row)
            .collect::<Vec<_>>()
            .join("\n")
    } else {
        "邻域观察: 3/5/10bps 内都没有可见挂单，当前只有结构位，没有明面流动性支撑/压制。"
            .to_string()
    };
    format!(
        "{:.2} {}\n来源: {}\n概览: 结构强度={}，距现价={:.1}bps\n{}\n墙持续: {}s ({})\n扫单风险: {}\n原因: {}",
        profile.level_price,
        label,
        source_names(&profile.level_sources),
        profile.level_strength,
        profile.level_distance_bps,
        band_rows,
        profile.wall_persistence_secs,
        format_persistence_state(profile.wall_persistence_state),
        format_sweep_risk(profile.sweep_risk),
        format_sweep_risk_reasons(&profile.sweep_risk_reasons)
    )
}

fn format_band_row(band: &NeighborhoodBandProfile) -> String {
    if band_is_empty(band) {
        return format!(
            "{}bps: 无可见挂单，买卖盘都为空，最大买墙 无，最大卖墙 无",
            trim_float(band.band_bps)
        );
    }

    format!(
        "{}bps: 买盘 {} / {} | 卖盘 {} / {} | {} | 最大买墙 {} | 最大卖墙 {}",
        trim_float(band.band_bps),
        format_btc(band.visible_bid_qty),
        format_notional(band.visible_bid_notional_usdt),
        format_btc(band.visible_ask_qty),
        format_notional(band.visible_ask_notional_usdt),
        format_band_balance_summary(
            band.visible_bid_qty,
            band.visible_bid_notional_usdt,
            band.visible_ask_qty,
            band.visible_ask_notional_usdt,
        ),
        format_optional_wall(band.largest_bid_wall.as_ref()),
        format_optional_wall(band.largest_ask_wall.as_ref()),
    )
}

fn format_level_row(level: &LiquidityLevel) -> String {
    format!(
        "{:.2} {} 强度={} 距离={:.1}bps 挂单量={} 名义金额={} 来源={}",
        level.price,
        side_label(level),
        level.strength,
        level.distance_bps,
        level
            .quantity
            .map(format_btc)
            .unwrap_or_else(|| "-".to_string()),
        level
            .notional_usdt
            .map(format_notional)
            .unwrap_or_else(|| "-".to_string()),
        source_names(&level.source),
    )
}

fn side_label(level: &LiquidityLevel) -> &'static str {
    if level.source.contains(&LiquiditySource::OrderBookAskWall) {
        "卖单墙"
    } else if level.source.contains(&LiquiditySource::OrderBookBidWall) {
        "买单墙"
    } else if level.source.contains(&LiquiditySource::RangeHigh) {
        "结构上沿"
    } else if level.source.contains(&LiquiditySource::RangeLow) {
        "结构下沿"
    } else {
        "结构位"
    }
}

fn is_wall(level: &LiquidityLevel) -> bool {
    level.source.contains(&LiquiditySource::OrderBookAskWall)
        || level.source.contains(&LiquiditySource::OrderBookBidWall)
}

fn source_names(sources: &[LiquiditySource]) -> String {
    sources
        .iter()
        .map(|source| format_source_name(*source))
        .collect::<Vec<_>>()
        .join("+")
}

fn optional_price(price: Option<f64>) -> String {
    price
        .map(|value| format!("{value:.2}"))
        .unwrap_or_else(|| "N/A".to_string())
}

fn format_spread(summary: &OrderBookSummary) -> String {
    match (summary.spread, summary.spread_bps) {
        (Some(spread), Some(spread_bps)) => format!("{spread:.2} ({spread_bps:.2}bps)"),
        _ => "N/A".to_string(),
    }
}

fn format_notional(value: f64) -> String {
    let value = normalize_zero(value, 0.005);
    if value >= 1_000_000.0 {
        format!("{:.2}M USDT", value / 1_000_000.0)
    } else if value >= 1_000.0 {
        format!("{:.2}K USDT", value / 1_000.0)
    } else {
        format!("{value:.2} USDT")
    }
}

fn format_btc(value: f64) -> String {
    let value = normalize_zero(value, 0.0005);
    format!("{value:.3} BTC")
}

fn normalize_zero(value: f64, epsilon: f64) -> f64 {
    if value.abs() < epsilon { 0.0 } else { value }
}

fn format_optional_wall(wall: Option<&LiquidityWallSnapshot>) -> String {
    let Some(wall) = wall else {
        return "无".to_string();
    };
    format!(
        "{} @ {:.2}",
        format_notional(wall.notional_usdt),
        wall.price
    )
}

fn format_band_balance_summary(
    bid_qty: f64,
    bid_notional: f64,
    ask_qty: f64,
    ask_notional: f64,
) -> String {
    let bid_notional = normalize_zero(bid_notional, 0.005);
    let ask_notional = normalize_zero(ask_notional, 0.005);
    let bid_qty = normalize_zero(bid_qty, 0.0005);
    let ask_qty = normalize_zero(ask_qty, 0.0005);

    if bid_notional <= 0.0 && ask_notional <= 0.0 {
        return "该带宽内无可见挂单".to_string();
    }

    if (bid_notional - ask_notional).abs() < 0.005 {
        return "买卖盘接近，厚度比 1.0x，失衡度 低".to_string();
    }

    let (dominant_label, dominant_qty, dominant_notional, passive_qty, passive_notional) =
        if bid_notional > ask_notional {
            ("买盘主导", bid_qty, bid_notional, ask_qty, ask_notional)
        } else {
            ("卖盘主导", ask_qty, ask_notional, bid_qty, bid_notional)
        };
    let ratio = if passive_notional <= 0.0 {
        None
    } else {
        Some(dominant_notional / passive_notional)
    };
    let imbalance = match ratio {
        None => "极高",
        Some(value) if value >= 3.0 => "高",
        Some(value) if value >= 1.5 => "中",
        _ => "低",
    };
    let diff_qty = (dominant_qty - passive_qty).max(0.0);
    let diff_notional = (dominant_notional - passive_notional).max(0.0);

    if bid_notional > ask_notional {
        format!(
            "买盘更厚，{}，厚度比 {}，失衡度 {}，多出 {} / {}",
            dominant_label,
            format_band_ratio(ratio),
            imbalance,
            format_btc(diff_qty),
            format_notional(diff_notional),
        )
    } else {
        format!(
            "卖盘更厚，{}，厚度比 {}，失衡度 {}，多出 {} / {}",
            dominant_label,
            format_band_ratio(ratio),
            imbalance,
            format_btc(diff_qty),
            format_notional(diff_notional),
        )
    }
}

fn format_band_ratio(ratio: Option<f64>) -> String {
    match ratio {
        None => "inf".to_string(),
        Some(value) => format!("{value:.1}x"),
    }
}

fn format_persistence_state(state: WallPersistenceState) -> &'static str {
    match state {
        WallPersistenceState::Active => "在场",
        WallPersistenceState::Absent => "离场",
    }
}

fn format_sweep_risk(risk: SweepRisk) -> &'static str {
    match risk {
        SweepRisk::Low => "低",
        SweepRisk::Medium => "中",
        SweepRisk::High => "高",
    }
}

fn format_sweep_risk_reasons(reasons: &[String]) -> String {
    if reasons.is_empty() {
        return "无".to_string();
    }
    reasons
        .iter()
        .map(|reason| match reason.as_str() {
            "structure is obvious" => "结构位很明显".to_string(),
            "near-field liquidity is thin" => "近场流动性偏薄".to_string(),
            "visible wall is short-lived" => "可见墙持续时间短".to_string(),
            "price is already close to the level" => "价格已经贴近该位".to_string(),
            other => other.to_string(),
        })
        .collect::<Vec<_>>()
        .join(" / ")
}

fn format_source_name(source: LiquiditySource) -> String {
    match source {
        LiquiditySource::RangeHigh => "区间上沿".to_string(),
        LiquiditySource::RangeLow => "区间下沿".to_string(),
        LiquiditySource::WindowHigh => "窗口高点".to_string(),
        LiquiditySource::WindowLow => "窗口低点".to_string(),
        LiquiditySource::SwingHigh => "摆动高点".to_string(),
        LiquiditySource::SwingLow => "摆动低点".to_string(),
        LiquiditySource::EqualHigh => "等高".to_string(),
        LiquiditySource::EqualLow => "等低".to_string(),
        LiquiditySource::OrderBookAskWall => "卖墙".to_string(),
        LiquiditySource::OrderBookBidWall => "买墙".to_string(),
    }
}

fn profile_has_visible_liquidity(profile: &StructureLiquidityProfile) -> bool {
    profile.bands.iter().any(|band| !band_is_empty(band))
}

fn band_is_empty(band: &NeighborhoodBandProfile) -> bool {
    normalize_zero(band.visible_bid_notional_usdt, 0.005) <= 0.0
        && normalize_zero(band.visible_ask_notional_usdt, 0.005) <= 0.0
        && band.largest_bid_wall.is_none()
        && band.largest_ask_wall.is_none()
}

fn trim_float(value: f64) -> String {
    if (value.round() - value).abs() < 0.001 {
        format!("{:.0}", value)
    } else {
        format!("{value:.1}")
    }
}

fn nearest_above_distance(map: &LiquidityMap) -> f64 {
    map.above
        .iter()
        .map(|level| level.distance_bps)
        .fold(f64::INFINITY, f64::min)
}

fn nearest_below_distance(map: &LiquidityMap) -> f64 {
    map.below
        .iter()
        .map(|level| level.distance_bps)
        .fold(f64::INFINITY, f64::min)
}
