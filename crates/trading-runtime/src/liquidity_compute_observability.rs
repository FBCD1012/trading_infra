use chrono::{DateTime, Utc};
use trading_core::{
    liquidity_engine::LiquidityEngineSnapshot, liquidity_wall_v2::LiquidityApiSnapshotV2,
};
use trading_infra::observability::{
    ProcessIdentity,
    compute::{ComputeInput, ComputeObserver, ComputeOperation, ComputeOutput},
};

use crate::liquidity_engine_state::LiquidityEngineState;

#[derive(Debug, Clone)]
pub struct LiquidityComputeObservers {
    engine_snapshot: ComputeObserver,
    wall_snapshot: ComputeObserver,
    depth_analysis: ComputeObserver,
    wall_analysis: ComputeObserver,
    depth_delta: ComputeObserver,
    wall_publish: ComputeObserver,
}

impl LiquidityComputeObservers {
    pub fn new(identity: ProcessIdentity, version: impl Into<String>) -> Self {
        let version = version.into();
        Self {
            engine_snapshot: ComputeObserver::new(
                identity.clone(),
                "liquidity-engine-snapshot",
                version.clone(),
            ),
            wall_snapshot: ComputeObserver::new(
                identity.clone(),
                "liquidity-wall-v2-snapshot",
                version.clone(),
            ),
            depth_analysis: ComputeObserver::new(
                identity.clone(),
                "liquidity-depth-analysis",
                version.clone(),
            ),
            wall_analysis: ComputeObserver::new(
                identity.clone(),
                "liquidity-wall-analysis",
                version.clone(),
            ),
            depth_delta: ComputeObserver::new(
                identity.clone(),
                "liquidity-depth-delta",
                version.clone(),
            ),
            wall_publish: ComputeObserver::new(identity, "liquidity-wall-publish", version),
        }
    }

    pub fn engine_snapshot(&self) -> &ComputeObserver {
        &self.engine_snapshot
    }

    pub fn wall_snapshot(&self) -> &ComputeObserver {
        &self.wall_snapshot
    }
    pub fn depth_analysis(&self) -> &ComputeObserver {
        &self.depth_analysis
    }
    pub fn wall_analysis(&self) -> &ComputeObserver {
        &self.wall_analysis
    }
    pub fn depth_delta(&self) -> &ComputeObserver {
        &self.depth_delta
    }
    pub fn wall_publish(&self) -> &ComputeObserver {
        &self.wall_publish
    }
}

pub fn engine_snapshot_operation(symbol: &str, state: &LiquidityEngineState) -> ComputeOperation {
    let now = Utc::now();
    ComputeOperation::new("liquidity.engine_snapshot")
        .with_symbol(symbol)
        .with_protocol_version("liquidity_api_snapshot.v1")
        .with_input(candle_input(now, state))
        .with_input(depth_input(now, state))
        .with_input(agg_trade_input(now, state))
        .with_input(book_ticker_input(now, state))
        .with_input(liquidation_input(now, state))
}

pub fn engine_snapshot_output(snapshot: &LiquidityEngineSnapshot) -> ComputeOutput {
    let confidence = snapshot
        .map
        .monitor
        .as_ref()
        .map(|monitor| format!("{:?}", monitor.data_confidence).to_ascii_lowercase())
        .unwrap_or_else(|| "unavailable".to_owned());
    ComputeOutput::new("liquidity_api_snapshot.v1")
        .with_event_id(format!(
            "liquidity:{}:{}",
            snapshot.generated_at.timestamp_millis(),
            snapshot
                .recent_agg_trades
                .last()
                .and_then(|trade| trade.aggregate_trade_id)
                .map(|value| value.to_string())
                .unwrap_or_else(|| "no-sequence".to_owned())
        ))
        .with_quality("execution_grade", snapshot.is_execution_grade)
        .with_quality("feed_timing", serde_json::json!({
            "schema_version": "feed_timing.v2",
            "max_event_age_ms": snapshot.latency.max_event_age_ms(),
            "max_measured_event_to_complete_ms": snapshot.latency.max_total_latency_ms,
            "depth": snapshot.latency.depth.as_ref().and_then(|feed| feed.timing_v2.as_ref()),
            "agg_trade": snapshot.latency.agg_trade.as_ref().and_then(|feed| feed.timing_v2.as_ref()),
            "book_ticker": snapshot.latency.book_ticker.as_ref().and_then(|feed| feed.timing_v2.as_ref()),
        }))
        .with_quality(
            "latency_execution_grade",
            snapshot.latency.is_execution_grade,
        )
        .with_quality(
            "orderbook_status",
            format!("{:?}", snapshot.map.orderbook_status).to_ascii_lowercase(),
        )
        .with_quality("data_confidence", confidence)
}

pub fn wall_snapshot_operation(
    symbol: &str,
    now_ms: i64,
    state: &LiquidityEngineState,
) -> ComputeOperation {
    let now = DateTime::<Utc>::from_timestamp_millis(now_ms).unwrap_or_else(Utc::now);
    ComputeOperation::new("liquidity.wall_v2_snapshot")
        .with_symbol(symbol)
        .with_protocol_version("liquidity_api_snapshot.v2")
        .with_input(state.wall_v2.as_ref().map_or_else(
            || depth_input(now, state),
            |engine| {
                let (age, continuous) = engine.depth_source_timing(now_ms);
                age.and_then(|age| u64::try_from(age).ok()).map_or_else(
                    || ComputeInput::unavailable("depth"),
                    |age| ComputeInput::fresh("depth", age).with_complete(continuous),
                )
            },
        ))
        .with_input(agg_trade_input(now, state))
        .with_input(book_ticker_input(now, state))
        .with_input(if state.wall_v2.is_some() {
            ComputeInput::fresh("wall_engine", 0).with_quality("available")
        } else {
            ComputeInput::unavailable("wall_engine")
        })
}

pub fn wall_snapshot_output(snapshot: &LiquidityApiSnapshotV2) -> ComputeOutput {
    ComputeOutput::new(&snapshot.schema_version)
        .with_event_id(format!(
            "wall:{}:{}:{}",
            snapshot.symbol,
            snapshot.run_id,
            snapshot.generated_at.timestamp_millis()
        ))
        .with_quality("warmed_up", snapshot.warmed_up)
        .with_quality(
            "depth_sequence_continuous",
            snapshot.depth_sequence_continuous,
        )
        .with_quality(
            "ready_for_wall_consumers",
            snapshot.ready_for_wall_consumers(),
        )
        .with_quality(
            "topology_available",
            snapshot.topology_observed_at.is_some(),
        )
}

fn candle_input(now: DateTime<Utc>, state: &LiquidityEngineState) -> ComputeInput {
    let candle = state
        .live_candle
        .as_ref()
        .or_else(|| state.futures_1m.last());
    candle.map_or_else(
        || ComputeInput::unavailable("futures_1m"),
        |candle| {
            ComputeInput::fresh("futures_1m", age_ms(now, candle.close_time))
                .with_sequence_id(candle.open_time.to_string())
        },
    )
}

fn depth_input(now: DateTime<Utc>, state: &LiquidityEngineState) -> ComputeInput {
    state.orderbook.as_ref().map_or_else(
        || ComputeInput::unavailable("depth"),
        |book| {
            ComputeInput::fresh("depth", age_ms(now, book.updated_at().timestamp_millis()))
                .with_complete(!state.needs_orderbook_resync)
                .with_quality(format!("{:?}", book.status()).to_ascii_lowercase())
                .with_sequence_id(book.last_update_id().to_string())
        },
    )
}

fn agg_trade_input(now: DateTime<Utc>, state: &LiquidityEngineState) -> ComputeInput {
    state.trade_buffer.last().map_or_else(
        || ComputeInput::unavailable("agg_trade"),
        |trade| {
            let sequence_id = trade
                .aggregate_trade_id
                .or(trade.last_trade_id)
                .map(|value| value.to_string());
            let mut input = ComputeInput::fresh(
                "agg_trade",
                age_ms(now, trade.local_received_at.timestamp_millis()),
            );
            if let Some(sequence_id) = sequence_id {
                input = input.with_sequence_id(sequence_id);
            }
            input
        },
    )
}

fn book_ticker_input(now: DateTime<Utc>, state: &LiquidityEngineState) -> ComputeInput {
    state.latest_book_ticker.as_ref().map_or_else(
        || ComputeInput::unavailable("book_ticker"),
        |ticker| {
            ComputeInput::fresh(
                "book_ticker",
                age_ms(now, ticker.local_received_at.timestamp_millis()),
            )
            .with_sequence_id(ticker.update_id.to_string())
        },
    )
}

fn liquidation_input(now: DateTime<Utc>, state: &LiquidityEngineState) -> ComputeInput {
    state.liquidation_buffer.last().map_or_else(
        || ComputeInput::unavailable("liquidation"),
        |liquidation| {
            ComputeInput::fresh(
                "liquidation",
                age_ms(now, liquidation.local_received_at.timestamp_millis()),
            )
        },
    )
}

fn age_ms(now: DateTime<Utc>, observed_at_ms: i64) -> u64 {
    now.timestamp_millis().saturating_sub(observed_at_ms).max(0) as u64
}

#[cfg(test)]
mod tests {
    use chrono::Utc;
    use trading_core::liquidity_wall_v2::LiquidityApiSnapshotV2;

    use crate::{
        liquidity_engine_snapshot::{LiquiditySnapshotPolicy, build_engine_snapshot_with_policy},
        liquidity_engine_state::{LiquidityEngineState, LiquidityEngineStatePolicy},
        liquidity_levels::LiquidityLevelPolicy,
        liquidity_monitor::LiquidityMonitorPolicy,
    };

    use super::*;

    fn empty_state() -> LiquidityEngineState {
        LiquidityEngineState::new(
            &LiquidityEngineStatePolicy {
                futures_1m_capacity: 32,
                depth_behavior_window_secs: vec![10, 30],
            },
            None,
        )
    }

    #[test]
    fn liquidity_compute_observability_projects_metadata_without_market_payloads() {
        let mut state = empty_state();
        let operation = engine_snapshot_operation("BTCUSDT", &state);
        let snapshot = build_engine_snapshot_with_policy(
            &LiquiditySnapshotPolicy {
                symbol: "BTCUSDT".to_owned(),
                levels: LiquidityLevelPolicy {
                    range_window_1m: 60,
                    swing_left_right: 2,
                    equal_level_tolerance_bps: 2.0,
                    wall_search_bps: 25.0,
                    top_n_levels: 10,
                    profile_top_n: 10,
                },
                monitor: LiquidityMonitorPolicy {
                    agg_trade_idle_timeout_ms: 30_000,
                },
                max_signal_latency_ms: 1_000,
                max_orderbook_age_ms: 1_000,
                open_interest_stale_after_secs: 60,
            },
            1_000,
            &mut state,
        );
        let output = engine_snapshot_output(&snapshot);
        let metadata = format!(
            "{} {}",
            serde_json::to_string(&operation).expect("operation JSON"),
            serde_json::to_string(&output).expect("output JSON")
        );

        for forbidden in [
            "current_price",
            "recent_agg_trades",
            "bid_price",
            "ask_price",
            "quantity",
            "depth_levels",
            "feature_vector",
        ] {
            assert!(
                !metadata.contains(forbidden),
                "leaked {forbidden}: {metadata}"
            );
        }
        assert!(metadata.contains("execution_grade"));
        assert!(metadata.contains("liquidity_api_snapshot.v1"));
    }

    #[test]
    fn wall_compute_observability_keeps_unready_snapshot_as_completed_quality() {
        let state = empty_state();
        let now_ms = Utc::now().timestamp_millis();
        let operation = wall_snapshot_operation("BTCUSDT", now_ms, &state);
        let snapshot = LiquidityApiSnapshotV2 {
            trade_input: None,
            aggregate_depth: None,
            adaptive_depth: None,
            near_book: None,
            schema_version: "liquidity_api_snapshot.v2".to_owned(),
            generated_at: Utc::now(),
            symbol: "BTCUSDT".to_owned(),
            run_id: "wall-run".to_owned(),
            config_hash: "sha256:test".to_owned(),
            warmed_up: false,
            trustworthy_bid_coverage_bps: 0.0,
            trustworthy_ask_coverage_bps: 0.0,
            topology_observed_at: None,
            depth_sequence_continuous: false,
            depth_age_ms: None,
            book_ticker_age_ms: None,
            agg_trade_age_ms: None,
            pending_attributions: 0,
            persistence_paused_low_disk: false,
            persistence_available_bytes: None,
            persistence_last_error: None,
            persistence_worker_running: false,
            persistence_topology_rows_rejected: 0,
            persistence_topology_logical_bytes: 0,
            persistence_topology_compressed_bytes: 0,
            persistence_topology_compression_ratio: None,
            persistence_topology_projected_bytes_per_day: None,
            bid_segments: Vec::new(),
            ask_segments: Vec::new(),
            vacuum_regions: Vec::new(),
            walls: Vec::new(),
        };
        let output = wall_snapshot_output(&snapshot);
        let metadata = format!(
            "{} {}",
            serde_json::to_string(&operation).expect("operation JSON"),
            serde_json::to_string(&output).expect("output JSON")
        );

        assert!(metadata.contains("\"warmed_up\":false"));
        assert!(metadata.contains("liquidity_api_snapshot.v2"));
        for forbidden in ["bid_segments", "ask_segments", "vacuum_regions", "walls"] {
            assert!(
                !metadata.contains(forbidden),
                "leaked {forbidden}: {metadata}"
            );
        }
    }
}
