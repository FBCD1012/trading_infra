use anyhow::Context;
use chrono::{DateTime, Utc};
use tokio::{sync::mpsc, time::Duration};
use tracing::warn;

use crate::liquidity::{
    domain::types::CurrentPriceSource,
    service::contracts::{LiquidityApiEventPayloadV1, LiquidityApiEventV1, LiquidityApiSnapshotV1},
};

const MAX_EVENT_FRAME_BYTES: usize = 1_048_576;

#[derive(Debug, Clone)]
pub(super) struct RealtimeLiquidityUpdate {
    pub(super) price: f64,
    pub(super) price_source: CurrentPriceSource,
    pub(super) generated_at: DateTime<Utc>,
    pub(super) snapshot: LiquidityApiSnapshotV1,
}

#[derive(Debug, Default)]
struct Utf8LineBuffer {
    bytes: Vec<u8>,
}

impl Utf8LineBuffer {
    fn push_chunk(&mut self, chunk: &[u8]) -> anyhow::Result<Vec<String>> {
        self.bytes.extend_from_slice(chunk);
        let mut lines = Vec::new();
        while let Some(newline_index) = self.bytes.iter().position(|byte| *byte == b'\n') {
            anyhow::ensure!(
                newline_index <= MAX_EVENT_FRAME_BYTES,
                "liquidity event frame exceeds {MAX_EVENT_FRAME_BYTES} bytes"
            );
            let mut frame = self.bytes.drain(..=newline_index).collect::<Vec<_>>();
            frame.pop();
            if frame.last() == Some(&b'\r') {
                frame.pop();
            }
            if frame.is_empty() {
                continue;
            }
            lines.push(String::from_utf8(frame).context("invalid liquidity event utf8")?);
        }
        anyhow::ensure!(
            self.bytes.len() <= MAX_EVENT_FRAME_BYTES,
            "liquidity event frame exceeds {MAX_EVENT_FRAME_BYTES} bytes"
        );
        Ok(lines)
    }
}

pub(super) fn spawn_liquidity_event_stream(
    endpoint: String,
    sender: mpsc::Sender<RealtimeLiquidityUpdate>,
    quiet_startup: bool,
) {
    tokio::spawn(async move {
        loop {
            match run_liquidity_event_stream_once(&endpoint, &sender).await {
                Ok(()) => break,
                Err(err) => {
                    if quiet_startup {
                        println!("[盘口事件] 事件流中断：{err:#}；1秒后重连");
                    } else {
                        warn!("liquidity event stream disconnected: {err:#}; reconnecting in 1s");
                    }
                    tokio::time::sleep(Duration::from_secs(1)).await;
                }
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
    let mut buffer = Utf8LineBuffer::default();
    while let Some(chunk) = response.chunk().await? {
        for line in buffer.push_chunk(&chunk)? {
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
    anyhow::bail!("liquidity event stream ended unexpectedly")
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
            agg_trade_transport: None,
            schema_version: event.schema_version,
            generated_at: event.generated_at,
            symbol: event.symbol,
            refresh_ms: event.refresh_ms,
            snapshot,
        },
    })
}

#[cfg(test)]
mod tests {
    use super::{MAX_EVENT_FRAME_BYTES, Utf8LineBuffer};

    #[test]
    fn utf8_line_buffer_preserves_character_split_across_chunks() {
        let line = "{\"message\":\"盘口更新\"}\n";
        let split_at = line.find('盘').expect("Chinese text is present") + 1;
        let bytes = line.as_bytes();
        let mut buffer = Utf8LineBuffer::default();

        assert!(
            buffer
                .push_chunk(&bytes[..split_at])
                .expect("partial UTF-8 must be buffered")
                .is_empty()
        );
        let frames = buffer
            .push_chunk(&bytes[split_at..])
            .expect("complete frame must decode");

        assert_eq!(frames, vec!["{\"message\":\"盘口更新\"}".to_string()]);
    }

    #[test]
    fn utf8_line_buffer_rejects_unbounded_frame() {
        let mut buffer = Utf8LineBuffer::default();
        let oversized = vec![b'x'; MAX_EVENT_FRAME_BYTES + 1];

        let err = buffer
            .push_chunk(&oversized)
            .expect_err("oversized event frame must be rejected");

        assert!(err.to_string().contains("exceeds"));
    }
}
