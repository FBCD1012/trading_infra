use super::*;
pub(in crate::app) fn format_estimated_liquidation_map_compact(
    map: &crate::liquidation_map::EstimatedLiquidationMap,
) -> String {
    if !map.ready {
        return format!("未来清算估算=未就绪({:?})", map.confidence);
    }
    let lower_long = selected_liquidation_band(map, true)
        .map(|band| {
            format!(
                "下方多头 {:.2}-{:.2} {} 强度{}",
                band.price_low,
                band.price_high,
                format_liquidation_amount_range(map, band, true),
                band.strength
            )
        })
        .unwrap_or_else(|| "下方多头 暂无".to_string());
    let upper_short = selected_liquidation_band(map, false)
        .map(|band| {
            format!(
                "上方空头 {:.2}-{:.2} {} 强度{}",
                band.price_low,
                band.price_high,
                format_liquidation_amount_range(map, band, false),
                band.strength
            )
        })
        .unwrap_or_else(|| "上方空头 暂无".to_string());
    let mode = if map.stabilized { "稳定/" } else { "" };
    format!(
        "未来清算估算={}置信度{:?} | {} | {}",
        mode, map.confidence, lower_long, upper_short
    )
}

#[allow(dead_code)]
pub(in crate::app) fn format_retail_crowding_event_compact(
    event: &crate::app::retail_crowding::RetailCrowdingDisplayEvent,
    now: DateTime<Utc>,
) -> String {
    match event {
        crate::app::retail_crowding::RetailCrowdingDisplayEvent::Stable {
            snapshot,
            stable_since,
        } => format_stable_crowding_line(snapshot, *stable_since, now),
        crate::app::retail_crowding::RetailCrowdingDisplayEvent::Shock { at } => format!(
            "[拥挤] {} | 瞬时冲击，原状态暂停参考",
            at.with_timezone(&Local).format("%H:%M")
        ),
        crate::app::retail_crowding::RetailCrowdingDisplayEvent::Invalid { at } => format!(
            "[拥挤] {} | 多空优势消失，暂停参考",
            at.with_timezone(&Local).format("%H:%M")
        ),
    }
}

pub(in crate::app) fn format_stable_retail_crowding_compact(
    stable: &crate::app::retail_crowding::StableRetailCrowding,
    now: DateTime<Utc>,
) -> String {
    format_stable_crowding_line(&stable.snapshot, stable.since, now)
}

fn format_stable_crowding_line(
    snapshot: &crate::observation::retail_crowding::RetailCrowdingSnapshot,
    stable_since: DateTime<Utc>,
    now: DateTime<Utc>,
) -> String {
    use crate::observation::retail_crowding::RetailCrowdingSide;
    let stable_seconds = now.signed_duration_since(stable_since).num_seconds().max(0);
    let time = now.with_timezone(&Local).format("%H:%M");
    match snapshot.dominant_side {
        RetailCrowdingSide::Long => format!(
            "[拥挤] {time} | 多{} > 空{} | 多入≈{} | 下清≈{} | 稳定{}s",
            snapshot.long.score,
            snapshot.short.score,
            format_zone_center(snapshot.long.entry_zone.as_ref()),
            format_zone_center(snapshot.long.liquidation_zone.as_ref()),
            stable_seconds
        ),
        RetailCrowdingSide::Short => format!(
            "[拥挤] {time} | 空{} > 多{} | 空入≈{} | 上清≈{} | 稳定{}s",
            snapshot.short.score,
            snapshot.long.score,
            format_zone_center(snapshot.short.entry_zone.as_ref()),
            format_zone_center(snapshot.short.liquidation_zone.as_ref()),
            stable_seconds
        ),
        RetailCrowdingSide::Balanced => {
            format!("[拥挤] {time} | 多空均衡 | 稳定{}s", stable_seconds)
        }
        RetailCrowdingSide::Unknown => format!("[拥挤] {time} | 状态未形成"),
    }
}

fn format_zone_center(
    zone: Option<&crate::observation::retail_crowding::RetailPriceZone>,
) -> String {
    zone.map_or_else(
        || "-".to_string(),
        |zone| format!("{:.0}", (zone.price_low + zone.price_high) * 0.5),
    )
}

fn selected_liquidation_band(
    map: &crate::liquidation_map::EstimatedLiquidationMap,
    long_side: bool,
) -> Option<&crate::liquidation_map::EstimatedLiquidationBand> {
    let selected_price = if long_side {
        map.selected_long_price_low
    } else {
        map.selected_short_price_low
    };
    selected_price
        .and_then(|price| {
            map.bands
                .iter()
                .find(|band| (band.price_low - price).abs() < 0.001)
        })
        .or_else(|| {
            map.bands
                .iter()
                .filter(|band| {
                    if long_side {
                        band.price_high <= map.current_price && band.long_liquidation_usdt > 0.0
                    } else {
                        band.price_low >= map.current_price && band.short_liquidation_usdt > 0.0
                    }
                })
                .max_by(|left, right| {
                    liquidation_side_amount(left, long_side)
                        .total_cmp(&liquidation_side_amount(right, long_side))
                })
        })
}

fn format_liquidation_amount_range(
    map: &crate::liquidation_map::EstimatedLiquidationMap,
    stable_band: &crate::liquidation_map::EstimatedLiquidationBand,
    long_side: bool,
) -> String {
    let stable_amount = liquidation_side_amount(stable_band, long_side);
    let raw_amount = map
        .raw_bands
        .iter()
        .find(|band| (band.price_low - stable_band.price_low).abs() < 0.001)
        .map(|band| liquidation_side_amount(band, long_side))
        .unwrap_or(stable_amount);
    if map.stabilized && (raw_amount - stable_amount).abs() > stable_amount.abs() * 0.01 {
        format!(
            "{}~{}",
            compact_usdt(stable_amount.min(raw_amount)),
            compact_usdt(stable_amount.max(raw_amount))
        )
    } else {
        format!("≈{}", compact_usdt(stable_amount))
    }
}

fn liquidation_side_amount(
    band: &crate::liquidation_map::EstimatedLiquidationBand,
    long_side: bool,
) -> f64 {
    if long_side {
        band.long_liquidation_usdt
    } else {
        band.short_liquidation_usdt
    }
}

pub(in crate::app) fn format_volume_profiles_compact(
    monitor: &crate::liquidity::domain::types::MonitorSnapshot,
) -> String {
    if !monitor.volume_profiles.is_empty() {
        return monitor
            .volume_profiles
            .iter()
            .map(format_tick_volume_profile_window_compact)
            .collect::<Vec<_>>()
            .join(" | ");
    }
    monitor
        .tick_volume_profile
        .as_ref()
        .map(format_tick_volume_profile_window_compact)
        .unwrap_or_else(|| "暂无".to_string())
}

fn format_tick_volume_profile_window_compact(
    profile: &crate::liquidity::domain::types::TickVolumeProfileSnapshot,
) -> String {
    format!(
        "{}:POC={} VA={}~{} delta={} 位置={}",
        volume_profile_window_label(profile),
        optional_price_compact(profile.poc_price),
        optional_price_compact(profile.value_area_low),
        optional_price_compact(profile.value_area_high),
        format_signed_btc_compact(profile.delta_volume),
        volume_profile_position(profile.current_position),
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
        format!("{base}/覆盖{}", compact_duration(profile.coverage_secs))
    } else {
        base.to_string()
    }
}

fn optional_price_compact(value: Option<f64>) -> String {
    value
        .map(|price| format!("{price:.2}"))
        .unwrap_or_else(|| "-".to_string())
}

fn format_signed_btc_compact(value: f64) -> String {
    format!("{value:+.3}BTC")
}

pub(in crate::app) fn feed_latency_label(
    feed: Option<&crate::liquidity::service::contracts::FeedLatencySnapshot>,
) -> String {
    optional_ms_label(feed.and_then(|feed| feed.total_latency_ms))
}

pub(in crate::app) fn optional_ms_label(value: Option<i64>) -> String {
    value
        .map(|value| format!("{value}ms"))
        .unwrap_or_else(|| "缺失".to_string())
}
