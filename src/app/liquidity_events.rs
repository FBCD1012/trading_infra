use anyhow::Context;
use chrono::{DateTime, Utc};
use tokio::{sync::mpsc, time::Duration};
use tracing::warn;

use crate::liquidity::{
    domain::types::CurrentPriceSource,
    service::contracts::{LiquidityApiEventPayloadV1, LiquidityApiEventV1, LiquidityApiSnapshotV1},
};

#[derive(Debug, Clone)]
pub(super) struct RealtimeLiquidityUpdate {
    pub(super) price: f64,
    pub(super) price_source: CurrentPriceSource,
    pub(super) generated_at: DateTime<Utc>,
    pub(super) snapshot: LiquidityApiSnapshotV1,
}

pub(super) fn spawn_liquidity_event_stream(
    endpoint: String,
    sender: mpsc::Sender<RealtimeLiquidityUpdate>,
    quiet_startup: bool,
) {
    tokio::spawn(async move {
        loop {
            if let Err(err) = run_liquidity_event_stream_once(&endpoint, &sender).await {
                if quiet_startup {
                    println!("[盘口事件] 事件流中断：{err:#}；1秒后重连");
                } else {
                    warn!("liquidity event stream disconnected: {err:#}; reconnecting in 1s");
                }
                tokio::time::sleep(Duration::from_secs(1)).await;
            }
        }
    });
}

async fn run_liquidity_event_stream_once(
    endpoint: &str,
    sender: &mpsc::Sender<RealtimeLiquidityUpdate>,
) -> anyhow::Result<()> {
    let client = reqwest::Client::new();
    let mut response = client.get(endpoint).send().await?.error_for_status()?;
    let mut buffer = String::new();
    while let Some(chunk) = response.chunk().await? {
        let text = std::str::from_utf8(&chunk).context("invalid liquidity event utf8")?;
        buffer.push_str(text);
        while let Some(newline_index) = buffer.find('\n') {
            let line: String = buffer.drain(..=newline_index).collect();
            let line = line.trim();
            if line.is_empty() {
                continue;
            }
            let event: LiquidityApiEventV1 = serde_json::from_str(line)
                .with_context(|| "failed to parse liquidity event line")?;
            if let Some(update) = realtime_update_from_liquidity_event(event) {
                if sender.send(update).await.is_err() {
                    return Ok(());
                }
            }
        }
    }
    Ok(())
}

fn realtime_update_from_liquidity_event(
    event: LiquidityApiEventV1,
) -> Option<RealtimeLiquidityUpdate> {
    let LiquidityApiEventPayloadV1::SnapshotUpdated { snapshot } = event.payload.clone() else {
        return None;
    };
    Some(RealtimeLiquidityUpdate {
        price: snapshot.liquidity_map.current_price,
        price_source: snapshot.liquidity_map.current_price_source,
        generated_at: event.generated_at,
        snapshot: LiquidityApiSnapshotV1 {
            schema_version: event.schema_version,
            generated_at: event.generated_at,
            symbol: event.symbol,
            refresh_ms: event.refresh_ms,
            snapshot,
        },
    })
}
