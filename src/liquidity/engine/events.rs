use crate::liquidity::{
    domain::types::{DataConfidence, LiquidityMap, WallQuality, WallQualitySnapshot},
    service::contracts::{
        LiquidityApiEventPayloadV1, LiquidityApiEventV1, LiquidityEventKind,
        OrderBookStatusChangeEvent, WallQualityChangeEvent,
    },
};

use super::{LIQUIDITY_SCHEMA_VERSION, LiquidityEngineSnapshot};
use crate::liquidity::engine::signals::distance_bps;

pub fn build_api_events(
    previous: Option<&LiquidityEngineSnapshot>,
    current: &LiquidityEngineSnapshot,
) -> Vec<LiquidityApiEventV1> {
    let mut events = vec![LiquidityApiEventV1 {
        schema_version: LIQUIDITY_SCHEMA_VERSION.to_string(),
        generated_at: current.generated_at,
        symbol: current.symbol.clone(),
        refresh_ms: current.refresh_ms,
        kind: LiquidityEventKind::SnapshotUpdated,
        payload: LiquidityApiEventPayloadV1::SnapshotUpdated {
            snapshot: current.to_api_snapshot().snapshot,
        },
    }];

    if previous.map(|snapshot| snapshot.high_signal.as_ref()) != Some(current.high_signal.as_ref())
    {
        events.push(LiquidityApiEventV1 {
            schema_version: LIQUIDITY_SCHEMA_VERSION.to_string(),
            generated_at: current.generated_at,
            symbol: current.symbol.clone(),
            refresh_ms: current.refresh_ms,
            kind: LiquidityEventKind::HighSignalChanged,
            payload: LiquidityApiEventPayloadV1::HighSignalChanged {
                previous: previous.and_then(|snapshot| snapshot.high_signal.clone()),
                current: current.high_signal.clone(),
            },
        });
    }

    if previous.map(|snapshot| &snapshot.latency) != Some(&current.latency) {
        events.push(LiquidityApiEventV1 {
            schema_version: LIQUIDITY_SCHEMA_VERSION.to_string(),
            generated_at: current.generated_at,
            symbol: current.symbol.clone(),
            refresh_ms: current.refresh_ms,
            kind: LiquidityEventKind::LatencyUpdated,
            payload: LiquidityApiEventPayloadV1::LatencyUpdated {
                latency: current.latency.clone(),
            },
        });
    }

    if previous.and_then(|snapshot| snapshot.book_ticker.as_ref()) != current.book_ticker.as_ref() {
        if let Some(book_ticker) = current.book_ticker.clone() {
            events.push(LiquidityApiEventV1 {
                schema_version: LIQUIDITY_SCHEMA_VERSION.to_string(),
                generated_at: current.generated_at,
                symbol: current.symbol.clone(),
                refresh_ms: current.refresh_ms,
                kind: LiquidityEventKind::BookTickerUpdated,
                payload: LiquidityApiEventPayloadV1::BookTickerUpdated {
                    book_ticker,
                    latency: current.latency.book_ticker.clone(),
                },
            });
        }
    }

    if previous
        .and_then(|snapshot| snapshot.high_signal.clone())
        .is_some()
        && current.high_signal.is_none()
        && !current.is_execution_grade
    {
        events.push(LiquidityApiEventV1 {
            schema_version: LIQUIDITY_SCHEMA_VERSION.to_string(),
            generated_at: current.generated_at,
            symbol: current.symbol.clone(),
            refresh_ms: current.refresh_ms,
            kind: LiquidityEventKind::ExecutionSignalInvalidated,
            payload: LiquidityApiEventPayloadV1::ExecutionSignalInvalidated {
                previous: previous.and_then(|snapshot| snapshot.high_signal.clone()),
                reason: "latency exceeded execution-grade threshold".to_string(),
            },
        });
    }

    let previous_status = previous.map(|snapshot| snapshot.map.orderbook_status);
    let current_confidence = current
        .map
        .monitor
        .as_ref()
        .map(|monitor| monitor.data_confidence)
        .unwrap_or(DataConfidence::Low);
    let previous_confidence = previous.and_then(|snapshot| {
        snapshot
            .map
            .monitor
            .as_ref()
            .map(|monitor| monitor.data_confidence)
    });
    if previous_status != Some(current.map.orderbook_status)
        || previous_confidence != Some(current_confidence)
    {
        events.push(LiquidityApiEventV1 {
            schema_version: LIQUIDITY_SCHEMA_VERSION.to_string(),
            generated_at: current.generated_at,
            symbol: current.symbol.clone(),
            refresh_ms: current.refresh_ms,
            kind: LiquidityEventKind::OrderbookStatusChanged,
            payload: LiquidityApiEventPayloadV1::OrderbookStatusChanged {
                change: OrderBookStatusChangeEvent {
                    previous_status,
                    current_status: current.map.orderbook_status,
                    previous_confidence,
                    current_confidence,
                },
            },
        });
    }

    let previous_walls = previous
        .map(|snapshot| key_wall_quality_snapshots(&snapshot.map))
        .unwrap_or_default();
    let current_walls = key_wall_quality_snapshots(&current.map);
    for current_wall in &current_walls {
        let previous_wall = previous_walls
            .iter()
            .find(|wall| wall.price == current_wall.price && wall.side == current_wall.side);
        if previous_wall != Some(current_wall) {
            events.push(LiquidityApiEventV1 {
                schema_version: LIQUIDITY_SCHEMA_VERSION.to_string(),
                generated_at: current.generated_at,
                symbol: current.symbol.clone(),
                refresh_ms: current.refresh_ms,
                kind: LiquidityEventKind::WallQualityChanged,
                payload: LiquidityApiEventPayloadV1::WallQualityChanged {
                    change: WallQualityChangeEvent {
                        previous: previous_wall.cloned(),
                        current: current_wall.clone(),
                    },
                },
            });
        }
    }

    events
}

fn key_wall_quality_snapshots(map: &LiquidityMap) -> Vec<WallQualitySnapshot> {
    let Some(monitor) = map.monitor.as_ref() else {
        return Vec::new();
    };

    monitor
        .wall_events
        .iter()
        .filter(|event| {
            let is_near_structure = map.structure_profiles.iter().any(|profile| {
                profile.level_side == event.side
                    && distance_bps(profile.level_price, event.price) <= 10.0
            });
            is_near_structure
                || event.reliable
                || !matches!(event.quality, WallQuality::Weak)
                || event.trade_confirmation_qty > 0.0
        })
        .map(|event| WallQualitySnapshot {
            price: event.price,
            side: event.side,
            notional_usdt: event.notional_usdt,
            persistence_secs: event.persistence_secs,
            spoof_score: event.spoof_score,
            absorption_score: event.absorption_score,
            quality: event.quality,
            spoof_risk: event.spoof_risk,
            absorption_signal: event.absorption_signal,
            reasons: event.reasons.clone(),
        })
        .collect()
}
