use std::{
    fs::OpenOptions,
    io::Write,
    path::{Path, PathBuf},
};

use chrono::{DateTime, Utc};
use serde_json::json;
use tracing::warn;

use crate::{
    config::Config,
    exchange::binance_ws::MarketStreamMessage,
    replay::{ReplayEventEnvelope, ReplayEventType},
    slo::FeedObservation,
    storage::{StorageRetention, rotate_compressed_if_needed},
};

use super::oi::OiRefreshOutcome;

pub(super) struct RuntimeRecorder {
    replay_path: PathBuf,
    slo_dir: PathBuf,
    sequence: u64,
    retention: StorageRetention,
}

impl RuntimeRecorder {
    pub(super) fn new(config: &Config) -> Self {
        Self {
            replay_path: PathBuf::from(&config.replay.strategy_dir).join("runtime_events.jsonl"),
            slo_dir: PathBuf::from(&config.slo.artifacts_dir),
            sequence: 0,
            retention: StorageRetention {
                max_file_bytes: config.storage.max_file_bytes,
                max_archives: config.storage.max_archives,
            },
        }
    }

    pub(super) fn record_market_stream(
        &mut self,
        message: &MarketStreamMessage,
        receive_time: DateTime<Utc>,
    ) {
        let receive_time_ms = receive_time.timestamp_millis();
        let (event_type, event_time_ms, feed, stream_id, payload) = match message {
            MarketStreamMessage::Futures(event) => (
                ReplayEventType::Kline,
                event.event_time,
                "kline",
                format!("futures_{}", event.kline.interval),
                json!({
                    "market": "futures",
                    "pair": event.pair,
                    "contract_type": event.contract_type,
                    "interval": event.kline.interval,
                    "open_time_ms": event.kline.start_time,
                    "close_time_ms": event.kline.close_time,
                    "close": event.kline.close,
                    "is_closed": event.kline.is_closed,
                }),
            ),
            MarketStreamMessage::Spot(event) => (
                ReplayEventType::Kline,
                event.event_time,
                "spot_kline",
                format!("spot_{}", event.kline.interval),
                json!({
                    "market": "spot",
                    "symbol": event.symbol,
                    "interval": event.kline.interval,
                    "open_time_ms": event.kline.start_time,
                    "close_time_ms": event.kline.close_time,
                    "close": event.kline.close,
                    "is_closed": event.kline.is_closed,
                }),
            ),
            MarketStreamMessage::AggTrade(event) => (
                ReplayEventType::Cvd,
                event.event_time,
                "cvd",
                "agg_trade".to_string(),
                json!({
                    "symbol": event.symbol,
                    "price": event.price,
                    "quantity": event.quantity,
                    "buyer_maker": event.is_buyer_maker,
                    "trade_time_ms": event.trade_time,
                }),
            ),
        };
        let sequence = self.next_sequence();
        self.append_replay_event(ReplayEventEnvelope {
            schema_version: 1,
            stream_id,
            sequence,
            event_type,
            event_time_ms,
            receive_time_ms,
            persist_time_ms: Utc::now().timestamp_millis(),
            source: "binance_ws".to_string(),
            symbol: "BTCUSDT".to_string(),
            payload,
        });
        self.append_slo_observation(feed, latency_observation(event_time_ms, receive_time_ms));
        if matches!(
            message,
            MarketStreamMessage::Futures(_) | MarketStreamMessage::AggTrade(_)
        ) {
            self.append_slo_observation(
                "price",
                latency_observation(event_time_ms, receive_time_ms),
            );
        }
    }

    pub(super) fn record_liquidity_snapshot(
        &mut self,
        snapshot: &crate::liquidity::service::contracts::LiquidityApiSnapshotV1,
        receive_time: DateTime<Utc>,
    ) {
        let receive_time_ms = receive_time.timestamp_millis();
        let event_time_ms = snapshot.generated_at.timestamp_millis();
        let sequence = self.next_sequence();
        self.append_replay_event(ReplayEventEnvelope {
            schema_version: 1,
            stream_id: "liquidity_snapshot".to_string(),
            sequence,
            event_type: ReplayEventType::Depth,
            event_time_ms,
            receive_time_ms,
            persist_time_ms: Utc::now().timestamp_millis(),
            source: "liquidity_service".to_string(),
            symbol: snapshot.symbol.clone(),
            payload: json!({
                "price": snapshot.snapshot.liquidity_map.current_price,
                "price_source": snapshot.snapshot.liquidity_map.current_price_source,
                "data_confidence": snapshot.snapshot.data_confidence,
                "orderbook_status": snapshot.snapshot.orderbook_status,
                "is_execution_grade": snapshot.snapshot.is_execution_grade,
                "max_total_latency_ms": snapshot.snapshot.latency.max_total_latency_ms,
                "max_orderbook_age_ms": snapshot.snapshot.latency.max_orderbook_age_ms,
                "depth_pressure": snapshot.snapshot.monitor.as_ref().map(|monitor| monitor.depth_pressure),
                "trade_flow": snapshot.snapshot.monitor.as_ref().and_then(|monitor| monitor.trade_flow.clone()),
                "liquidation_flow": snapshot.snapshot.monitor.as_ref().and_then(|monitor| monitor.liquidation_flow.clone()),
                "estimated_liquidation_map": snapshot.snapshot.monitor.as_ref().and_then(|monitor| monitor.estimated_liquidation_map.clone()),
                "retail_crowding": snapshot.snapshot.monitor.as_ref().and_then(|monitor| monitor.retail_crowding.clone()),
            }),
        });
        self.append_slo_observation("price", latency_observation(event_time_ms, receive_time_ms));
        self.append_slo_observation(
            "liquidity",
            latency_observation(event_time_ms, receive_time_ms),
        );
        if let Some(latency) = snapshot.snapshot.latency.max_total_latency_ms {
            self.append_slo_observation(
                "liquidity_execution",
                FeedObservation::ok(latency.max(0) as u64),
            );
        } else {
            self.append_slo_observation("liquidity_execution", FeedObservation::missing());
        }
    }

    pub(super) fn record_open_interest_outcome(
        &mut self,
        outcome: &OiRefreshOutcome,
        receive_time: DateTime<Utc>,
    ) {
        let receive_time_ms = receive_time.timestamp_millis();
        let event_time_ms = outcome
            .point
            .as_ref()
            .map(|point| point.ts)
            .unwrap_or(receive_time_ms);
        let sequence = self.next_sequence();
        self.append_replay_event(ReplayEventEnvelope {
            schema_version: 1,
            stream_id: "open_interest".to_string(),
            sequence,
            event_type: ReplayEventType::OpenInterest,
            event_time_ms,
            receive_time_ms,
            persist_time_ms: Utc::now().timestamp_millis(),
            source: "binance_rest".to_string(),
            symbol: "BTCUSDT".to_string(),
            payload: json!({
                "open_interest": outcome.point.as_ref().map(|point| point.open_interest),
                "attempts": outcome.attempts,
                "error": outcome.error,
            }),
        });
        let observation = if outcome.point.is_some() {
            latency_observation(event_time_ms, receive_time_ms)
        } else {
            FeedObservation {
                latency_ms: None,
                disconnected: true,
                dropped_events: 0,
            }
        };
        self.append_slo_observation("open_interest", observation);
    }

    fn next_sequence(&mut self) -> u64 {
        self.sequence = self.sequence.saturating_add(1);
        self.sequence
    }

    fn append_replay_event(&self, event: ReplayEventEnvelope) {
        if let Err(err) = rotate_compressed_if_needed(&self.replay_path, self.retention) {
            warn!("failed to rotate runtime replay log: {err:#}");
        }
        if let Err(err) = append_json_line(&self.replay_path, &event) {
            warn!("failed to append runtime replay event: {err:#}");
        }
    }

    fn append_slo_observation(&self, feed: &str, observation: FeedObservation) {
        let path = self.slo_dir.join(format!("{feed}.jsonl"));
        if let Err(err) = rotate_compressed_if_needed(&path, self.retention) {
            warn!("failed to rotate runtime slo observation for {feed}: {err:#}");
        }
        if let Err(err) = append_json_line(&path, &observation) {
            warn!("failed to append runtime slo observation for {feed}: {err:#}");
        }
    }
}

fn latency_observation(event_time_ms: i64, receive_time_ms: i64) -> FeedObservation {
    let latency_ms = receive_time_ms.saturating_sub(event_time_ms).max(0) as u64;
    FeedObservation::ok(latency_ms)
}

fn append_json_line<T: serde::Serialize>(path: &Path, value: &T) -> anyhow::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let mut file = OpenOptions::new().create(true).append(true).open(path)?;
    let line = serde_json::to_string(value)?;
    writeln!(file, "{line}")?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use chrono::TimeZone;

    use super::*;
    use crate::{
        exchange::binance_ws::{ContinuousKlineEvent, KlinePayload, MarketStreamMessage},
        replay::load_replay_events_jsonl,
        slo::load_feed_observations_jsonl,
    };

    #[test]
    fn recorder_writes_market_kline_replay_and_slo_jsonl() {
        let suffix = format!(
            "{}_{}",
            std::process::id(),
            Utc::now().timestamp_nanos_opt().unwrap_or_default()
        );
        let mut config = Config::default();
        config.replay.strategy_dir = format!("/tmp/runtime_recorder_replay_{suffix}");
        config.slo.artifacts_dir = format!("/tmp/runtime_recorder_slo_{suffix}");
        let mut recorder = RuntimeRecorder::new(&config);
        let event_time = Utc.timestamp_millis_opt(1_000).single().unwrap();
        let receive_time = Utc.timestamp_millis_opt(1_125).single().unwrap();

        recorder.record_market_stream(
            &MarketStreamMessage::Futures(ContinuousKlineEvent {
                event_type: "continuous_kline".to_string(),
                event_time: event_time.timestamp_millis(),
                pair: "BTCUSDT".to_string(),
                contract_type: "PERPETUAL".to_string(),
                kline: KlinePayload {
                    start_time: 1_000,
                    close_time: 60_999,
                    interval: "1m".to_string(),
                    open: "100".to_string(),
                    close: "101".to_string(),
                    high: "102".to_string(),
                    low: "99".to_string(),
                    volume: "1".to_string(),
                    is_closed: false,
                },
            }),
            receive_time,
        );

        let events = load_replay_events_jsonl(
            &PathBuf::from(&config.replay.strategy_dir).join("runtime_events.jsonl"),
        )
        .expect("replay events");
        let slo = load_feed_observations_jsonl(
            &PathBuf::from(&config.slo.artifacts_dir).join("kline.jsonl"),
        )
        .expect("slo observations");
        let price_slo = load_feed_observations_jsonl(
            &PathBuf::from(&config.slo.artifacts_dir).join("price.jsonl"),
        )
        .expect("price slo observations");

        assert_eq!(events.len(), 1);
        assert_eq!(events[0].event_type, ReplayEventType::Kline);
        assert_eq!(events[0].receive_time_ms, 1_125);
        assert_eq!(events[0].payload["interval"], "1m");
        assert_eq!(slo, vec![FeedObservation::ok(125)]);
        assert_eq!(price_slo, vec![FeedObservation::ok(125)]);
    }

    #[test]
    fn recorder_writes_failed_open_interest_as_unavailable_slo() {
        let suffix = format!(
            "{}_{}",
            std::process::id(),
            Utc::now().timestamp_nanos_opt().unwrap_or_default()
        );
        let mut config = Config::default();
        config.replay.strategy_dir = format!("/tmp/runtime_recorder_oi_replay_{suffix}");
        config.slo.artifacts_dir = format!("/tmp/runtime_recorder_oi_slo_{suffix}");
        let mut recorder = RuntimeRecorder::new(&config);

        recorder.record_open_interest_outcome(
            &OiRefreshOutcome {
                point: None,
                error: Some("timeout".to_string()),
                attempts: 3,
            },
            Utc.timestamp_millis_opt(2_000).single().unwrap(),
        );

        let slo = load_feed_observations_jsonl(
            &PathBuf::from(&config.slo.artifacts_dir).join("open_interest.jsonl"),
        )
        .expect("slo observations");

        assert_eq!(slo.len(), 1);
        assert!(slo[0].latency_ms.is_none());
        assert!(slo[0].disconnected);
    }
}
