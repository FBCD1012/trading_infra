use super::*;
pub(super) fn format_structure_levels(levels: &[LiquidityLevel]) -> String {
    let rows = levels
        .iter()
        .filter(|level| !is_wall(level))
        .map(format_level_row)
        .collect::<Vec<_>>();
    format_rows(rows)
}

pub(super) fn format_wall_levels(
    levels: &[LiquidityLevel],
    wall_source: LiquiditySource,
) -> String {
    let rows = levels
        .iter()
        .filter(|level| level.source.contains(&wall_source))
        .map(format_level_row)
        .collect::<Vec<_>>();
    format_rows(rows)
}

pub(super) fn format_depth_levels(levels: Option<&Vec<OrderBookDepthLevel>>) -> String {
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

pub(super) fn format_rows(rows: Vec<String>) -> String {
    if rows.is_empty() {
        "无".to_string()
    } else {
        rows.join("\n")
    }
}

pub(super) fn format_structure_profiles(profiles: &[StructureLiquidityProfile]) -> String {
    if profiles.is_empty() {
        return "无".to_string();
    }
    profiles
        .iter()
        .map(format_structure_profile)
        .collect::<Vec<_>>()
        .join("\n\n")
}

pub(super) fn format_structure_profile(profile: &StructureLiquidityProfile) -> String {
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

pub(super) fn format_band_row(band: &NeighborhoodBandProfile) -> String {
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

pub(super) fn format_level_row(level: &LiquidityLevel) -> String {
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

pub(super) fn side_label(level: &LiquidityLevel) -> &'static str {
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

pub(super) fn is_wall(level: &LiquidityLevel) -> bool {
    level.source.contains(&LiquiditySource::OrderBookAskWall)
        || level.source.contains(&LiquiditySource::OrderBookBidWall)
}

pub(super) fn source_names(sources: &[LiquiditySource]) -> String {
    sources
        .iter()
        .map(|source| format_source_name(*source))
        .collect::<Vec<_>>()
        .join("+")
}

pub(super) fn optional_price(price: Option<f64>) -> String {
    price
        .map(|value| format!("{value:.2}"))
        .unwrap_or_else(|| "N/A".to_string())
}

pub(super) fn format_spread(summary: &OrderBookSummary) -> String {
    match (summary.spread, summary.spread_bps) {
        (Some(spread), Some(spread_bps)) => format!("{spread:.2} ({spread_bps:.2}bps)"),
        _ => "N/A".to_string(),
    }
}

pub(super) fn format_notional(value: f64) -> String {
    let value = normalize_zero(value, 0.005);
    if value >= 1_000_000.0 {
        format!("{:.2}M USDT", value / 1_000_000.0)
    } else if value >= 1_000.0 {
        format!("{:.2}K USDT", value / 1_000.0)
    } else {
        format!("{value:.2} USDT")
    }
}

pub(super) fn format_btc(value: f64) -> String {
    let value = normalize_zero(value, 0.0005);
    format!("{value:.3} BTC")
}

pub(super) fn normalize_zero(value: f64, epsilon: f64) -> f64 {
    if value.abs() < epsilon { 0.0 } else { value }
}

pub(super) fn format_optional_wall(wall: Option<&LiquidityWallSnapshot>) -> String {
    let Some(wall) = wall else {
        return "无".to_string();
    };
    format!(
        "{} @ {:.2}",
        format_notional(wall.notional_usdt),
        wall.price
    )
}

pub(super) fn format_band_balance_summary(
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

pub(super) fn format_band_ratio(ratio: Option<f64>) -> String {
    match ratio {
        None => "inf".to_string(),
        Some(value) => format!("{value:.1}x"),
    }
}

pub(super) fn format_persistence_state(state: WallPersistenceState) -> &'static str {
    match state {
        WallPersistenceState::Active => "在场",
        WallPersistenceState::Absent => "离场",
    }
}

pub(super) fn format_sweep_risk(risk: SweepRisk) -> &'static str {
    match risk {
        SweepRisk::Low => "低",
        SweepRisk::Medium => "中",
        SweepRisk::High => "高",
    }
}

pub(super) fn format_sweep_risk_reasons(reasons: &[String]) -> String {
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

pub(super) fn format_source_name(source: LiquiditySource) -> String {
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

pub(super) fn profile_has_visible_liquidity(profile: &StructureLiquidityProfile) -> bool {
    profile.bands.iter().any(|band| !band_is_empty(band))
}

pub(super) fn band_is_empty(band: &NeighborhoodBandProfile) -> bool {
    normalize_zero(band.visible_bid_notional_usdt, 0.005) <= 0.0
        && normalize_zero(band.visible_ask_notional_usdt, 0.005) <= 0.0
        && band.largest_bid_wall.is_none()
        && band.largest_ask_wall.is_none()
}

pub(super) fn trim_float(value: f64) -> String {
    if (value.round() - value).abs() < 0.001 {
        format!("{:.0}", value)
    } else {
        format!("{value:.1}")
    }
}

pub(super) fn nearest_above_distance(map: &LiquidityMap) -> f64 {
    map.above
        .iter()
        .map(|level| level.distance_bps)
        .fold(f64::INFINITY, f64::min)
}

pub(super) fn nearest_below_distance(map: &LiquidityMap) -> f64 {
    map.below
        .iter()
        .map(|level| level.distance_bps)
        .fold(f64::INFINITY, f64::min)
}
