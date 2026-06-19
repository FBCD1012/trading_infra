use chrono::{DateTime, Utc};

use crate::{
    config::Config,
    liquidity::{
        domain::types::{
            DataConfidence, LiquidityMap, LiquiditySide, LiquiditySource, LiquidityWallSnapshot,
            OrderBookStatus, WallQuality,
        },
        service::contracts::{HighSignalSnapshot, HighSignalType, LiquidityLatencySnapshot},
    },
};

use super::PinnedHighSignal;

#[derive(Debug, Clone)]
pub struct HighSignal {
    pub signal_type: HighSignalType,
    pub message: String,
    pub api_snapshot: HighSignalSnapshot,
}

pub fn update_pinned_signal(
    config: &Config,
    pinned_signal: &mut Option<PinnedHighSignal>,
    map: &LiquidityMap,
    latency: &LiquidityLatencySnapshot,
    captured_at: DateTime<Utc>,
) {
    if !latency.is_execution_grade {
        return;
    }

    if let Some(signal) = detect_high_signal(config, map, latency, captured_at) {
        match pinned_signal {
            Some(current) if current.message == signal.message => {}
            Some(current) if current.signal_type == signal.signal_type => {
                *current = PinnedHighSignal {
                    signal_type: signal.signal_type,
                    message: signal.message,
                    snapshot_map: map.clone(),
                    api_snapshot: signal.api_snapshot,
                };
            }
            _ => {
                if pinned_signal.is_none() {
                    *pinned_signal = Some(PinnedHighSignal {
                        signal_type: signal.signal_type,
                        message: signal.message,
                        snapshot_map: map.clone(),
                        api_snapshot: signal.api_snapshot,
                    });
                }
            }
        }
    }
}

pub fn detect_high_signal(
    _config: &Config,
    map: &LiquidityMap,
    latency: &LiquidityLatencySnapshot,
    captured_at: DateTime<Utc>,
) -> Option<HighSignal> {
    if !latency.is_execution_grade {
        return None;
    }
    if map.orderbook_status != OrderBookStatus::Ready {
        return None;
    }

    let monitor = map.monitor.as_ref()?;
    if monitor.data_confidence == DataConfidence::Low {
        return None;
    }

    let profile = map
        .structure_profiles
        .iter()
        .filter(|profile| profile.level_distance_bps <= 8.0 && profile.level_strength >= 75)
        .find(|profile| {
            let Some(band_5) = profile
                .bands
                .iter()
                .find(|band| (band.band_bps - 5.0).abs() < 0.001)
            else {
                return false;
            };

            let (same_notional, opposite_notional, wall_notional) = match profile.level_side {
                LiquiditySide::Above => (
                    band_5.visible_ask_notional_usdt,
                    band_5.visible_bid_notional_usdt,
                    band_5
                        .largest_ask_wall
                        .as_ref()
                        .map(|wall| wall.notional_usdt)
                        .unwrap_or_default(),
                ),
                LiquiditySide::Below => (
                    band_5.visible_bid_notional_usdt,
                    band_5.visible_ask_notional_usdt,
                    band_5
                        .largest_bid_wall
                        .as_ref()
                        .map(|wall| wall.notional_usdt)
                        .unwrap_or_default(),
                ),
            };
            let wall_quality = matching_wall_quality(map, profile.level_side, profile.level_price);
            let wall_can_trigger = !matches!(
                wall_quality,
                Some(WallQuality::SuspectSpoof | WallQuality::Weak)
            );

            let dominance_ok = same_notional >= 8_000_000.0
                && (opposite_notional <= 0.0 || same_notional / opposite_notional >= 1.5)
                && wall_can_trigger;
            let wall_ok = profile.wall_persistence_secs >= 10
                && wall_notional >= 3_000_000.0
                && wall_can_trigger;
            dominance_ok || wall_ok
        })?;

    let band_5 = profile
        .bands
        .iter()
        .find(|band| (band.band_bps - 5.0).abs() < 0.001)?;
    let band_10 = profile
        .bands
        .iter()
        .find(|band| (band.band_bps - 10.0).abs() < 0.001);

    let (signal_type, side_label, wall_notional) = match profile.level_side {
        LiquiditySide::Above => (
            HighSignalType::AbovePressure,
            "上方压制",
            band_5
                .largest_ask_wall
                .as_ref()
                .map(|wall| wall.notional_usdt)
                .unwrap_or_default(),
        ),
        LiquiditySide::Below => (
            HighSignalType::BelowSupport,
            "下方承接",
            band_5
                .largest_bid_wall
                .as_ref()
                .map(|wall| wall.notional_usdt)
                .unwrap_or_default(),
        ),
    };
    let confidence = match monitor.data_confidence {
        DataConfidence::High => "高可信",
        DataConfidence::Medium => "中可信",
        DataConfidence::Low => "低可信",
    };

    let message = format!(
        "类型={} | 结构位={:.2} | 距离={:.1}bps | 强度={} | 来源={}\n{}\n{}\n最大墙持续={}s | 盘口={} | 信号价={:.2}",
        side_label,
        profile.level_price,
        profile.level_distance_bps,
        profile.level_strength,
        signal_source_names(&profile.level_sources),
        format_signal_band(profile.level_side, band_5),
        band_10
            .map(|band| format_signal_band(profile.level_side, band))
            .unwrap_or_else(|| "10bps流动性: 数据不足".to_string()),
        profile.wall_persistence_secs,
        confidence,
        map.current_price,
    );

    Some(HighSignal {
        signal_type,
        message: message.clone(),
        api_snapshot: HighSignalSnapshot {
            signal_type,
            signal_label: side_label.to_string(),
            structure_price: profile.level_price,
            distance_bps: profile.level_distance_bps,
            strength: profile.level_strength,
            level_side: profile.level_side,
            level_sources: profile.level_sources.clone(),
            same_side_notional_5bps: match profile.level_side {
                LiquiditySide::Above => band_5.visible_ask_notional_usdt,
                LiquiditySide::Below => band_5.visible_bid_notional_usdt,
            },
            opposite_side_notional_5bps: match profile.level_side {
                LiquiditySide::Above => band_5.visible_bid_notional_usdt,
                LiquiditySide::Below => band_5.visible_ask_notional_usdt,
            },
            wall_notional,
            wall_quality: matching_wall_quality(map, profile.level_side, profile.level_price),
            wall_persistence_secs: profile.wall_persistence_secs,
            signal_price: map.current_price,
            captured_at,
            signal_age_ms: Some(0),
            data_latency_ms: latency.max_total_latency_ms,
            is_execution_grade: latency.is_execution_grade,
            message,
        },
    })
}

pub fn matching_wall_quality(
    map: &LiquidityMap,
    side: LiquiditySide,
    structure_price: f64,
) -> Option<WallQuality> {
    let monitor = map.monitor.as_ref()?;
    monitor
        .wall_events
        .iter()
        .filter(|event| event.side == side)
        .min_by(|a, b| {
            distance_bps(a.price, structure_price)
                .partial_cmp(&distance_bps(b.price, structure_price))
                .unwrap_or(std::cmp::Ordering::Equal)
        })
        .map(|event| event.quality)
}

pub fn distance_bps(target: f64, current: f64) -> f64 {
    if current.abs() < f64::EPSILON {
        0.0
    } else {
        ((target - current).abs() / current) * 10_000.0
    }
}

fn format_signal_band(
    side: LiquiditySide,
    band: &crate::liquidity::domain::types::NeighborhoodBandProfile,
) -> String {
    match side {
        LiquiditySide::Above => format!(
            "{}bps流动性: 卖盘={} / {} | 买盘={} / {} | 最大卖墙={}",
            trim_signal_bps(band.band_bps),
            format_btc_compact(band.visible_ask_qty),
            format_notional_compact(band.visible_ask_notional_usdt),
            format_btc_compact(band.visible_bid_qty),
            format_notional_compact(band.visible_bid_notional_usdt),
            format_signal_wall(band.largest_ask_wall.as_ref()),
        ),
        LiquiditySide::Below => format!(
            "{}bps流动性: 买盘={} / {} | 卖盘={} / {} | 最大买墙={}",
            trim_signal_bps(band.band_bps),
            format_btc_compact(band.visible_bid_qty),
            format_notional_compact(band.visible_bid_notional_usdt),
            format_btc_compact(band.visible_ask_qty),
            format_notional_compact(band.visible_ask_notional_usdt),
            format_signal_wall(band.largest_bid_wall.as_ref()),
        ),
    }
}

fn format_signal_wall(wall: Option<&LiquidityWallSnapshot>) -> String {
    wall.map(|wall| {
        format!(
            "{} / {} @ {:.2}",
            format_btc_compact(wall.qty),
            format_notional_compact(wall.notional_usdt),
            wall.price
        )
    })
    .unwrap_or_else(|| "未确认".to_string())
}

fn signal_source_names(sources: &[LiquiditySource]) -> String {
    sources
        .iter()
        .map(|source| match source {
            LiquiditySource::RangeHigh => "区间上沿",
            LiquiditySource::RangeLow => "区间下沿",
            LiquiditySource::WindowHigh => "窗口高点",
            LiquiditySource::WindowLow => "窗口低点",
            LiquiditySource::SwingHigh => "摆动高点",
            LiquiditySource::SwingLow => "摆动低点",
            LiquiditySource::EqualHigh => "等高",
            LiquiditySource::EqualLow => "等低",
            LiquiditySource::OrderBookAskWall => "盘口卖墙",
            LiquiditySource::OrderBookBidWall => "盘口买墙",
        })
        .collect::<Vec<_>>()
        .join("+")
}

fn trim_signal_bps(value: f64) -> String {
    if (value.fract()).abs() < 0.001 {
        format!("{value:.0}")
    } else {
        format!("{value:.1}")
    }
}

fn format_btc_compact(value: f64) -> String {
    format!("{value:.3} BTC")
}

fn format_notional_compact(value: f64) -> String {
    if value >= 1_000_000.0 {
        format!("{:.1}M", value / 1_000_000.0)
    } else if value >= 1_000.0 {
        format!("{:.1}K", value / 1_000.0)
    } else {
        format!("{value:.0}")
    }
}
