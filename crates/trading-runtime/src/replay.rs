use std::path::Path;

use anyhow::Context;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ReplayEventType {
    Price,
    Kline,
    Depth,
    OpenInterest,
    Cvd,
    Liquidation,
    FeedHealth,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ReplayEventEnvelope {
    pub schema_version: u32,
    pub stream_id: String,
    pub sequence: u64,
    pub event_type: ReplayEventType,
    pub event_time_ms: i64,
    pub receive_time_ms: i64,
    pub persist_time_ms: i64,
    pub source: String,
    pub symbol: String,
    pub payload: serde_json::Value,
}

impl ReplayEventEnvelope {
    pub fn new(
        sequence: u64,
        event_type: ReplayEventType,
        event_time_ms: i64,
        receive_time_ms: i64,
    ) -> Self {
        Self {
            schema_version: 1,
            stream_id: "test".to_string(),
            sequence,
            event_type,
            event_time_ms,
            receive_time_ms,
            persist_time_ms: receive_time_ms,
            source: "unit-test".to_string(),
            symbol: "BTCUSDT".to_string(),
            payload: serde_json::json!({}),
        }
    }
}

pub fn sort_replay_events(events: &mut [ReplayEventEnvelope]) {
    events.sort_by(|a, b| {
        a.receive_time_ms
            .cmp(&b.receive_time_ms)
            .then_with(|| a.sequence.cmp(&b.sequence))
    });
}

pub fn verify_no_future_inputs(
    decision_receive_time_ms: i64,
    events: &[ReplayEventEnvelope],
) -> anyhow::Result<()> {
    for event in events {
        if event.receive_time_ms > decision_receive_time_ms {
            anyhow::bail!(
                "future input detected: sequence={} receive_time_ms={} decision_receive_time_ms={}",
                event.sequence,
                event.receive_time_ms,
                decision_receive_time_ms
            );
        }
    }
    Ok(())
}

pub fn replay_events_to_jsonl(events: &[ReplayEventEnvelope]) -> anyhow::Result<String> {
    trading_infra::storage::jsonl::encode_all(events).context("failed to serialize replay events")
}

pub fn load_replay_events_jsonl(path: &Path) -> anyhow::Result<Vec<ReplayEventEnvelope>> {
    trading_infra::storage::jsonl::read_all(path)
        .with_context(|| format!("failed to load replay events {}", path.display()))
}
