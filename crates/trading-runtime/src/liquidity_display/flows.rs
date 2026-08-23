use super::*;
pub(super) fn format_trade_flow_section(map: &LiquidityMap) -> String {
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

pub(super) fn format_tick_volume_profile(
    profile: &trading_core::liquidity_domain::TickVolumeProfileSnapshot,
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
        volume_profile_position(profile.current_position),
    )
}

pub(super) fn volume_profile_window_label(
    profile: &trading_core::liquidity_domain::TickVolumeProfileSnapshot,
) -> String {
    let base = match profile.window_secs {
        600 => "10m",
        3_600 => "1h",
        14_400 => "4h",
        86_400 => "24h",
        _ => "VP",
    };
    if profile.coverage_secs + 60 < profile.window_secs {
        format!("{base}/覆盖{}", compact_duration(profile.coverage_secs))
    } else {
        base.to_string()
    }
}

pub(super) fn format_tick_volume_profiles(
    monitor: &trading_core::liquidity_domain::MonitorSnapshot,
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

pub(super) fn format_volume_node(
    node: Option<&trading_core::liquidity_domain::VolumeProfileNode>,
) -> String {
    node.map(|node| format!("{:.2}/{}", node.price, format_btc(node.volume)))
        .unwrap_or_else(|| "-".to_string())
}

pub(super) fn format_liquidation_flow(
    flow: &trading_core::liquidity_domain::LiquidationFlowSummary,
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
        compact_usdt(flow.window_10m.long_liq_usdt),
        compact_usdt(flow.window_10m.short_liq_usdt),
        signed_compact_usdt(flow.window_10m.net_long_minus_short_usdt),
        flow.window_10m.event_count,
        compact_usdt(flow.largest_liq_usdt_10m),
        bias,
        compact_usdt(flow.window_5m.long_liq_usdt),
        compact_usdt(flow.window_5m.short_liq_usdt),
        flow.last_side.as_deref().unwrap_or("-"),
        flow.last_age_ms
            .map(|age| age.to_string())
            .unwrap_or_else(|| "-".to_string())
    )
}

pub(super) fn format_depth_changes_section(map: &LiquidityMap) -> String {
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

pub(super) fn format_signed_btc(value: f64) -> String {
    format!("{value:+.3} BTC")
}

pub(super) fn format_cvd_trend(trend: CvdTrend) -> &'static str {
    match trend {
        CvdTrend::Up => "上行",
        CvdTrend::Down => "下行",
        CvdTrend::Flat => "走平",
        CvdTrend::Unavailable => "暂不判定",
    }
}

pub(super) fn format_price_volume_relation(relation: PriceVolumeRelation) -> &'static str {
    match relation {
        PriceVolumeRelation::Consistent => "一致",
        PriceVolumeRelation::Divergent => "背离",
        PriceVolumeRelation::Unavailable => "暂不判定",
    }
}

pub(super) fn format_pct_change(change: Option<f64>) -> String {
    match change {
        Some(value) => format!("{value:+.0}%"),
        None => "信号不足".to_string(),
    }
}

pub(super) fn distance_bps(target: f64, current: f64) -> f64 {
    if current.abs() < f64::EPSILON {
        0.0
    } else {
        ((target - current).abs() / current) * 10_000.0
    }
}
