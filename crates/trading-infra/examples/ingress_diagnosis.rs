//! Opt-in, bounded public-stream diagnosis. No REST, models, or production files.
use chrono::Utc;
use serde_json::{Value, json};
use std::{
    path::PathBuf,
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::time::Instant;
use trading_core::market_ingress::MarketFeedKind;
use trading_infra::{
    market_tape::{
        MarketTapeSet, MarketTapeSettings, RawMarketPayload, subscribe_journaled_binance_stream,
    },
    observability::ProcessIdentity,
    websocket_transport::{
        ConnectionEstablishedHook, HeartbeatSettings, ReceiveQueuePolicy,
        connect_binance_websocket_with_heartbeat_settings,
    },
};

#[derive(Default)]
struct Evidence {
    frames: Vec<Value>,
    transport: Vec<Value>,
}
type Shared = Arc<Mutex<Evidence>>;

fn record(rows: &Shared, payload: &[u8], received: i64) -> anyhow::Result<()> {
    let parsed: Value = serde_json::from_slice(payload)?;
    let data = parsed.get("data").unwrap_or(&parsed);
    if let Some(event) = data.get("E").and_then(Value::as_i64) {
        rows.lock()
            .unwrap()
            .frames
            .push(json!({"event":event,"received":received,
            "consumed":Utc::now().timestamp_millis(),"u":data.get("u"),"pu":data.get("pu")}));
    }
    Ok(())
}

async fn probe(
    feed: MarketFeedKind,
    taped: bool,
    root: PathBuf,
    proxy: String,
    deadline: Instant,
    rows: Shared,
) -> anyhow::Result<Value> {
    let url = match feed {
        MarketFeedKind::Depth => {
            "wss://fstream.binance.com/public/stream?streams=btcusdt@depth@100ms"
        }
        _ => "wss://fstream.binance.com/public/ws/btcusdt@bookTicker",
    };
    let observer_rows = rows.clone();
    let hook = ConnectionEstablishedHook::new(|| {}).with_transport_observer(move |event| {
        observer_rows
            .lock()
            .unwrap()
            .transport
            .push(json!({"at":Utc::now().timestamp_millis(),
            "event":format!("{event:?}")}));
    });
    let settings = HeartbeatSettings {
        receive_queue_policy: ReceiveQueuePolicy::Backpressure,
        ..Default::default()
    };
    if taped {
        let (set, guard) = MarketTapeSet::open(
            MarketTapeSettings {
                root,
                enabled_feeds: [feed].into_iter().collect(),
                ..Default::default()
            },
            ProcessIdentity::with_ids(
                "ingress-diagnosis",
                "isolated",
                format!("probe-{}", std::process::id()),
            ),
        )?;
        let ingress = set.ingress(feed, "BTCUSDT")?;
        let mut reader = set.reader(feed, "BTCUSDT")?;
        let (stop, mut rx) = tokio::sync::watch::channel(false);
        let timer = tokio::spawn(async move {
            tokio::time::sleep_until(deadline).await;
            let _ = stop.send(true);
        });
        let result = subscribe_journaled_binance_stream(
            url,
            &ingress,
            &mut reader,
            Duration::from_secs(30),
            Some(&proxy),
            Some(&hook),
            settings,
            Some(&mut rx),
            |_, _| async { Ok(()) },
            move |frame| {
                let result = match &frame.payload {
                    RawMarketPayload::Text(p) | RawMarketPayload::Binary(p) => record(
                        &rows,
                        p,
                        frame
                            .identity
                            .as_ref()
                            .unwrap()
                            .received_at
                            .timestamp_millis(),
                    ),
                    _ => Ok(()),
                };
                async move { result }
            },
        )
        .await;
        timer.abort();
        let health = json!(set.health_snapshot().streams.iter().map(|s|json!({
            "received":s.received_sequence,"durable":s.durable_sequence,"consumed":s.consumed_sequence,
            "write_errors":s.write_errors,"sync_errors":s.sync_errors,"fatal_error":s.fatal_error,
            "max_commit_oldest_age_us":s.max_commit_oldest_age_us
        })).collect::<Vec<_>>());
        guard.shutdown().await?;
        result?;
        Ok(health)
    } else {
        let mut socket = tokio::time::timeout(
            Duration::from_secs(20),
            connect_binance_websocket_with_heartbeat_settings(
                url,
                Some(&proxy),
                Duration::from_secs(30),
                settings,
                Some(&hook),
            ),
        )
        .await??;
        loop {
            tokio::select! {
                biased;
                _ = tokio::time::sleep_until(deadline) => { socket.request_stop(); break; }
                next = socket.next_message() => {
                    let Some(frame) = next? else { break; };
                    record(&rows,&frame.message.into_data(),frame.received_at.timestamp_millis())?;
                }
            }
        }
        while let Some(frame) = socket.next_message().await? {
            record(
                &rows,
                &frame.message.into_data(),
                frame.received_at.timestamp_millis(),
            )?;
        }
        Ok(Value::Null)
    }
}

fn stats(mut values: Vec<i64>) -> Value {
    values.sort_unstable();
    if values.is_empty() {
        return json!({"n":0});
    }
    let q = |p: f64| values[((values.len() as f64 * p) as usize).min(values.len() - 1)];
    json!({"n":values.len(),"p50":q(0.5),"p95":q(0.95),"p99":q(0.99),"max":values.last(),
        "over_1000":values.iter().filter(|v| **v>1000).count()})
}

#[tokio::main(worker_threads = 8)]
async fn main() -> anyhow::Result<()> {
    let root = PathBuf::from(
        std::env::args()
            .nth(1)
            .ok_or_else(|| anyhow::anyhow!("provide a NEW temporary output directory"))?,
    );
    anyhow::ensure!(!root.exists(), "output directory must not already exist");
    std::fs::create_dir_all(&root)?;
    let proxy =
        std::env::var("INGRESS_PROBE_PROXY").unwrap_or_else(|_| "http://127.0.0.1:7897".into());
    let started = Utc::now();
    let deadline = Instant::now() + Duration::from_secs(120);
    let mut tasks = Vec::new();
    for feed in [MarketFeedKind::Depth, MarketFeedKind::BookTicker] {
        for taped in [false, true] {
            let label = format!(
                "{}-{}",
                feed.as_str(),
                if taped { "tape" } else { "receive-only" }
            );
            let rows = Shared::default();
            let task = tokio::spawn(probe(
                feed,
                taped,
                root.join(&label),
                proxy.clone(),
                deadline,
                rows.clone(),
            ));
            tasks.push((label, rows, task));
        }
    }
    let mut summaries = Vec::new();
    for (label, rows, task) in tasks {
        let result = task.await;
        let rows = rows.lock().unwrap();
        let health = match result {
            Ok(Ok(h)) => json!({"health":h}),
            other => json!({"error":format!("{other:?}")}),
        };
        std::fs::write(
            root.join(format!("{label}.json")),
            serde_json::to_vec(&json!({"started":started,
            "ended":Utc::now(),"frames":rows.frames,"transport":rows.transport,"result":health}))?,
        )?;
        summaries.push(json!({"probe":label,"event_to_receipt_ms":stats(rows.frames.iter().map(|f|f["received"].as_i64().unwrap()-f["event"].as_i64().unwrap()).collect()),
            "receipt_to_consume_ms":stats(rows.frames.iter().map(|f|f["consumed"].as_i64().unwrap()-f["received"].as_i64().unwrap()).collect()),"result":health}));
    }
    println!(
        "{}",
        json!({"started":started,"ended":Utc::now(),"directory":root,"probes":summaries})
    );
    Ok(())
}
