use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::{
    crowd_entry::forecast::{ZoneBand, ZoneSource},
    liquidity::service::LiquidityApiSnapshotV1,
};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CandidateZone {
    pub band: ZoneBand,
    pub sources: Vec<ZoneSource>,
}

pub fn plan_zones(
    snapshot: &LiquidityApiSnapshotV1,
    half_width_bps: f64,
) -> anyhow::Result<Vec<CandidateZone>> {
    let map = &snapshot.snapshot.liquidity_map;
    let mut candidates = Vec::new();
    let current_price = map.current_price;
    if current_price.is_finite() && current_price > 0.0 {
        let round_step = round_step(current_price);
        let round = (current_price / round_step).round() * round_step;
        let half_round = (current_price / round_step).floor() * round_step + round_step / 2.0;
        candidates.push((round, ZoneSource::Round));
        candidates.push((half_round, ZoneSource::HalfRound));
    }
    push_optional(&mut candidates, map.range_high, ZoneSource::RangeHigh);
    push_optional(&mut candidates, map.range_low, ZoneSource::RangeLow);
    push_optional(&mut candidates, map.window_high, ZoneSource::WindowHigh);
    push_optional(&mut candidates, map.window_low, ZoneSource::WindowLow);

    let monitor = snapshot.snapshot.monitor.as_ref().or(map.monitor.as_ref());
    if let Some(profile) = monitor.and_then(|monitor| {
        monitor
            .volume_profiles
            .iter()
            .find(|profile| profile.window_secs == 600 && profile.ready)
            .or_else(|| {
                monitor
                    .tick_volume_profile
                    .as_ref()
                    .filter(|profile| profile.window_secs == 600 && profile.ready)
            })
    }) {
        push_optional(&mut candidates, profile.poc_price, ZoneSource::VolumePoc);
        push_optional(
            &mut candidates,
            profile.value_area_high,
            ZoneSource::VolumeValueHigh,
        );
        push_optional(
            &mut candidates,
            profile.value_area_low,
            ZoneSource::VolumeValueLow,
        );
        push_optional(
            &mut candidates,
            profile.nearest_upper_hvn.as_ref().map(|node| node.price),
            ZoneSource::HighVolumeNode,
        );
        push_optional(
            &mut candidates,
            profile.nearest_lower_hvn.as_ref().map(|node| node.price),
            ZoneSource::HighVolumeNode,
        );
    }

    let mut merged = BTreeMap::<String, CandidateZone>::new();
    for (price, source) in candidates {
        if !price.is_finite() || price <= 0.0 {
            continue;
        }
        let band = ZoneBand::normalized(price, half_width_bps)?;
        let key = band.id_component();
        let zone = merged.entry(key).or_insert_with(|| CandidateZone {
            band,
            sources: Vec::new(),
        });
        if !zone.sources.contains(&source) {
            zone.sources.push(source);
        }
    }
    let mut zones = merged.into_values().collect::<Vec<_>>();
    zones.sort_by(|left, right| left.band.center.total_cmp(&right.band.center));
    Ok(zones)
}

fn push_optional(candidates: &mut Vec<(f64, ZoneSource)>, price: Option<f64>, source: ZoneSource) {
    if let Some(price) = price {
        candidates.push((price, source));
    }
}

fn round_step(price: f64) -> f64 {
    if price >= 10_000.0 {
        1_000.0
    } else if price >= 1_000.0 {
        100.0
    } else if price >= 100.0 {
        10.0
    } else {
        1.0
    }
}

#[cfg(test)]
mod tests {
    use chrono::{TimeZone, Utc};

    use crate::liquidity::{
        domain::types::{
            CurrentPriceSource, DataConfidence, DepthPressure, LiquidityMap, LiquidityStatus,
            MonitorSnapshot, OrderBookStatus, TickVolumeProfileSnapshot, VolumeProfileNode,
            VolumeProfilePosition,
        },
        service::{
            HighSignalDisplayMode, LiquidityApiSnapshotV1, LiquidityLatencySnapshot,
            LiquiditySnapshotPayloadV1, MarketClockSnapshot,
        },
    };

    use super::plan_zones;
    use crate::crowd_entry::forecast::ZoneSource;

    fn profile_node(price: f64) -> VolumeProfileNode {
        VolumeProfileNode {
            price,
            volume: 20.0,
            buy_volume: 12.0,
            sell_volume: 8.0,
            delta_volume: 4.0,
            distance_bps: 0.0,
        }
    }

    fn test_snapshot() -> LiquidityApiSnapshotV1 {
        let now = Utc.timestamp_millis_opt(1_800_000).unwrap();
        let profile = TickVolumeProfileSnapshot {
            ready: true,
            window_secs: 600,
            coverage_secs: 600,
            bucket_size: 10.0,
            trade_count: 200,
            total_volume: 100.0,
            buy_volume: 55.0,
            sell_volume: 45.0,
            delta_volume: 10.0,
            poc_price: Some(100_000.0),
            value_area_high: Some(100_400.0),
            value_area_low: Some(99_600.0),
            nearest_upper_hvn: Some(profile_node(100_800.0)),
            nearest_lower_hvn: Some(profile_node(99_200.0)),
            nearest_upper_lvn: None,
            nearest_lower_lvn: None,
            buy_poc_price: None,
            sell_poc_price: None,
            delta_poc_price: None,
            current_position: VolumeProfilePosition::InsideValueArea,
        };
        let monitor = MonitorSnapshot {
            data_confidence: DataConfidence::High,
            orderbook_age_ms: Some(100),
            trade_flow: None,
            tick_volume_profile: Some(profile.clone()),
            volume_profiles: vec![profile],
            liquidation_flow: None,
            estimated_liquidation_map: None,
            retail_crowding: None,
            depth_bands: Vec::new(),
            depth_pressure: DepthPressure::Mixed,
            wall_events: Vec::new(),
        };
        let map = LiquidityMap {
            status: LiquidityStatus::Ready,
            orderbook_status: OrderBookStatus::Ready,
            current_price: 100_050.0,
            current_price_source: CurrentPriceSource::AggTradeLast,
            range_high: Some(100_500.0),
            range_low: Some(99_500.0),
            window_open: 100_000.0,
            window_high: Some(100_300.0),
            window_low: Some(99_700.0),
            orderbook_summary: None,
            above: Vec::new(),
            below: Vec::new(),
            structure_profiles: Vec::new(),
            monitor: Some(monitor.clone()),
        };
        LiquidityApiSnapshotV1 {
            agg_trade_transport: None,
            schema_version: "v1".into(),
            generated_at: now,
            symbol: "BTCUSDT".into(),
            refresh_ms: 500,
            snapshot: LiquiditySnapshotPayloadV1 {
                liquidity_map: map,
                monitor: Some(monitor),
                high_signal: None,
                pinned_high_signal: None,
                high_signal_display_mode: HighSignalDisplayMode::None,
                orderbook_status: OrderBookStatus::Ready,
                data_confidence: DataConfidence::High,
                latency: LiquidityLatencySnapshot {
                    depth: None,
                    agg_trade: None,
                    book_ticker: None,
                    freshest: None,
                    max_total_latency_ms: Some(100),
                    max_orderbook_age_ms: Some(100),
                    is_execution_grade: true,
                },
                market_clock: MarketClockSnapshot {
                    latest_exchange_event_time: Some(now),
                    latest_transaction_time: Some(now),
                    latest_local_received_at: Some(now),
                    engine_processed_at: now,
                    emitted_at: now,
                },
                closed_kline_health: Default::default(),
                recent_agg_trades: Vec::new(),
                depth_behavior: None,
                depth_behavior_health: Default::default(),
                open_interest: crate::open_interest::OpenInterestSnapshotV1::default(),
                ten_minute_pricing: None,
                signal_age_ms: None,
                is_execution_grade: true,
            },
        }
    }

    #[test]
    fn planner_keeps_distinct_zones_and_merges_overlapping_sources() {
        let zones = plan_zones(&test_snapshot(), 5.0).expect("zones should plan");

        assert!(
            zones.len() >= 6,
            "distinct candidate zones must be retained"
        );
        assert!(
            zones
                .iter()
                .any(|zone| zone.sources.contains(&ZoneSource::RangeHigh))
        );
        assert!(
            zones
                .iter()
                .any(|zone| zone.sources.contains(&ZoneSource::VolumeValueHigh))
        );
        let merged = zones
            .iter()
            .find(|zone| zone.sources.contains(&ZoneSource::Round))
            .expect("round zone");
        assert!(merged.sources.contains(&ZoneSource::VolumePoc));
    }
}
