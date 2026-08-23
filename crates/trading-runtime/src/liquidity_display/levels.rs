use super::*;
pub(super) fn format_recent_key_levels(map: &LiquidityMap) -> String {
    let above = format_key_level_side(map, LiquiditySide::Above, "上方关键位");
    let below = format_key_level_side(map, LiquiditySide::Below, "下方关键位");
    format!("{above}\n\n{below}")
}

pub(super) fn format_key_level_side(
    map: &LiquidityMap,
    side: LiquiditySide,
    title: &str,
) -> String {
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

pub(super) fn format_key_level_row(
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

pub(super) fn matching_wall_event<'a>(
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

pub(super) fn format_band_brief(side: LiquiditySide, band: &NeighborhoodBandProfile) -> String {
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

pub(super) fn format_band_brief_compare(
    side: LiquiditySide,
    band: &NeighborhoodBandProfile,
) -> String {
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

pub(super) fn format_profile_note(profile: &StructureLiquidityProfile) -> Option<String> {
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

pub(super) fn profile_primary_wall(
    profile: &StructureLiquidityProfile,
) -> Option<&LiquidityWallSnapshot> {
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

pub(super) fn format_wall_events(map: &LiquidityMap) -> String {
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

pub(super) fn format_wall_quality(quality: WallQuality) -> &'static str {
    match quality {
        WallQuality::Confirmed => "可信墙",
        WallQuality::SuspectSpoof => "可疑假挂单",
        WallQuality::Absorbing => "吸收墙",
        WallQuality::PossibleIceberg => "疑似冰山/补单",
        WallQuality::Weak => "弱墙",
    }
}

pub(super) fn format_spoof_risk(risk: SpoofRisk) -> &'static str {
    match risk {
        SpoofRisk::Low => "低",
        SpoofRisk::Medium => "中",
        SpoofRisk::High => "高",
    }
}

pub(super) fn format_absorption_signal(signal: AbsorptionSignal) -> &'static str {
    match signal {
        AbsorptionSignal::None => "无",
        AbsorptionSignal::Weak => "弱",
        AbsorptionSignal::Strong => "强",
    }
}

pub(super) fn format_wall_quality_reasons(reasons: &[String]) -> String {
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

pub(super) fn format_refill_suspicion(event: &WallEventSummary) -> &'static str {
    match event.quality {
        WallQuality::PossibleIceberg => "高",
        WallQuality::Absorbing if event.refill_ratio >= 0.6 => "中",
        _ if event.refill_ratio >= 0.6 => "中",
        _ if event.refill_ratio > 0.2 => "低",
        _ => "无",
    }
}

pub(super) fn format_wall_quality_conclusion(event: &WallEventSummary) -> &'static str {
    match event.quality {
        WallQuality::Confirmed => "可信墙，压制/承接有效性更高",
        WallQuality::Absorbing => "真实承接/压制更可信",
        WallQuality::PossibleIceberg => "有补单嫌疑，像隐藏流动性代理",
        WallQuality::SuspectSpoof => "更像展示墙，不能单独信",
        WallQuality::Weak => "参考价值有限，先看结构位",
    }
}

pub(super) fn format_price_state(map: &LiquidityMap) -> &'static str {
    if nearest_above_distance(map) <= 10.0 {
        "测试上沿"
    } else if nearest_below_distance(map) <= 10.0 {
        "测试下沿"
    } else {
        "区间内部"
    }
}

pub(super) fn format_liquidity_state_line(map: &LiquidityMap) -> &'static str {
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

pub(super) fn format_risk_state(map: &LiquidityMap) -> &'static str {
    if nearest_above_distance(map) <= 10.0 || nearest_below_distance(map) <= 10.0 {
        "观察假突破"
    } else {
        "继续观察"
    }
}
