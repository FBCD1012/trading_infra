use std::{
    collections::HashMap,
    fs::OpenOptions,
    io::{BufWriter, Write},
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
        mpsc::{Receiver, RecvTimeoutError, SyncSender, TrySendError, sync_channel},
    },
    thread::JoinHandle,
    time::Duration,
};

use chrono::{DateTime, Utc};
use serde_json::json;
use tracing::warn;

use crate::{
    config::Config,
    exchange::binance_ws::MarketStreamMessage,
    open_interest::OiRefreshOutcome,
    replay::{ReplayEventEnvelope, ReplayEventType},
    slo::FeedObservation,
    storage::{StorageMaintenance, StorageRetention, rotate_compressed_if_needed},
};

use trading_infra::storage::managed_csv::{CsvHeaderPolicy, append_csv_row, append_csv_rows};

pub(super) struct RuntimeRecorder {
    replay_path: PathBuf,
    slo_dir: PathBuf,
    sequence: u64,
    retention: StorageRetention,
    writer: Option<RuntimeRecorderWriter>,
}

const RUNTIME_RECORDER_QUEUE_CAPACITY: usize = 8_192;
const RUNTIME_RECORDER_BATCH_LINES: usize = 1_024;
const RUNTIME_RECORDER_FLUSH_INTERVAL: Duration = Duration::from_millis(250);

struct RuntimeRecorderWriter {
    tx: SyncSender<RuntimeRecorderCommand>,
    worker: Option<JoinHandle<()>>,
    dropped_lines: Arc<AtomicU64>,
}

enum RuntimeRecorderCommand {
    Record(RuntimeRecorderRecord),
    RecordConfirmed(
        RuntimeRecorderRecord,
        std::sync::mpsc::Sender<Result<(), String>>,
    ),
    Shutdown(std::sync::mpsc::Sender<Result<(), String>>),
}

enum RuntimeRecorderRecord {
    JsonLine(RuntimeRecorderLine),
    CsvRow(RuntimeRecorderCsvRow),
}

struct RuntimeRecorderLine {
    path: PathBuf,
    line: String,
}

struct RuntimeRecorderCsvRow {
    path: PathBuf,
    header: String,
    fields: Vec<String>,
    policy: CsvHeaderPolicy,
}

struct RuntimeRecorderWriterConfig {
    retention: StorageRetention,
    maintenance: StorageMaintenance,
    budget_bytes: u64,
    slo_dir: PathBuf,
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
            writer: None,
        }
    }

    pub(super) fn new_async(config: &Config, maintenance: StorageMaintenance) -> Self {
        let mut recorder = Self::new(config);
        let (tx, rx) = sync_channel(RUNTIME_RECORDER_QUEUE_CAPACITY);
        let dropped_lines = Arc::new(AtomicU64::new(0));
        let writer_dropped_lines = Arc::clone(&dropped_lines);
        let writer_config = RuntimeRecorderWriterConfig {
            retention: recorder.retention,
            maintenance,
            budget_bytes: config.storage.research_budget_bytes,
            slo_dir: recorder.slo_dir.clone(),
        };
        let worker = std::thread::Builder::new()
            .name("runtime-recorder-writer".to_string())
            .spawn(move || {
                run_runtime_recorder_writer(rx, writer_config, writer_dropped_lines);
            })
            .expect("runtime recorder writer thread should start");
        recorder.writer = Some(RuntimeRecorderWriter {
            tx,
            worker: Some(worker),
            dropped_lines,
        });
        recorder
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
                request_count: None,
                requested_assets: None,
                returned_assets: None,
                batch_size: None,
                retry_count: None,
            }
        };
        self.append_slo_observation("open_interest", observation);
    }

    fn next_sequence(&mut self) -> u64 {
        self.sequence = self.sequence.saturating_add(1);
        self.sequence
    }

    fn append_replay_event(&self, event: ReplayEventEnvelope) {
        if let Err(err) = self.append_json_record(&self.replay_path, &event) {
            warn!("failed to append runtime replay event: {err:#}");
        }
    }

    fn append_slo_observation(&self, feed: &str, observation: FeedObservation) {
        let path = self.slo_dir.join(format!("{feed}.jsonl"));
        if let Err(err) = self.append_json_record(&path, &observation) {
            warn!("failed to append runtime slo observation for {feed}: {err:#}");
        }
    }

    fn append_json_record<T: serde::Serialize>(
        &self,
        path: &Path,
        value: &T,
    ) -> anyhow::Result<()> {
        if let Some(writer) = &self.writer {
            let line = serde_json::to_string(value)?;
            self.enqueue_record(
                writer,
                RuntimeRecorderRecord::JsonLine(RuntimeRecorderLine {
                    path: path.to_path_buf(),
                    line,
                }),
            )
        } else {
            rotate_compressed_if_needed(path, self.retention)?;
            append_json_line(path, value)
        }
    }

    pub(super) fn record_csv_row_confirmed(
        &self,
        path: impl AsRef<Path>,
        header: &str,
        fields: Vec<String>,
        policy: CsvHeaderPolicy,
    ) -> anyhow::Result<()> {
        let path = path.as_ref();
        let Some(writer) = &self.writer else {
            rotate_compressed_if_needed(path, self.retention)?;
            return append_csv_row(path, header, &fields, policy);
        };
        let (ack_tx, ack_rx) = std::sync::mpsc::channel();
        let command = RuntimeRecorderCommand::RecordConfirmed(
            RuntimeRecorderRecord::CsvRow(RuntimeRecorderCsvRow {
                path: path.to_path_buf(),
                header: header.to_string(),
                fields,
                policy,
            }),
            ack_tx,
        );
        match writer.tx.try_send(command) {
            Ok(()) => {}
            Err(TrySendError::Full(_)) => {
                record_runtime_recorder_drop(&self.slo_dir)?;
                anyhow::bail!("runtime recorder queue is full; confirmed CSV row was not accepted");
            }
            Err(TrySendError::Disconnected(_)) => {
                record_runtime_recorder_drop(&self.slo_dir)?;
                anyhow::bail!(
                    "runtime recorder writer disconnected; confirmed CSV row was dropped"
                );
            }
        }
        ack_rx
            .recv_timeout(Duration::from_secs(30))
            .map_err(|error| {
                anyhow::anyhow!("runtime recorder write acknowledgement failed: {error}")
            })?
            .map_err(anyhow::Error::msg)
    }

    fn enqueue_record(
        &self,
        writer: &RuntimeRecorderWriter,
        record: RuntimeRecorderRecord,
    ) -> anyhow::Result<()> {
        match writer.tx.try_send(RuntimeRecorderCommand::Record(record)) {
            Ok(()) => Ok(()),
            Err(TrySendError::Full(_)) => {
                writer.dropped_lines.fetch_add(1, Ordering::Relaxed);
                anyhow::bail!("runtime recorder queue is full; record was not accepted")
            }
            Err(TrySendError::Disconnected(_)) => {
                if let Err(slo_err) = crate::slo::append_feed_observation_jsonl(
                    &self.slo_dir,
                    "runtime_recorder",
                    FeedObservation::dropped(1),
                ) {
                    writer.dropped_lines.fetch_add(1, Ordering::Relaxed);
                    anyhow::bail!(
                        "runtime recorder writer disconnected; dropped SLO also failed: {slo_err:#}"
                    );
                }
                anyhow::bail!("runtime recorder writer disconnected; record dropped")
            }
        }
    }

    pub(super) async fn shutdown(&mut self) -> anyhow::Result<()> {
        let Some(writer) = self.writer.take() else {
            return Ok(());
        };
        tokio::task::spawn_blocking(move || writer.shutdown_blocking())
            .await
            .map_err(anyhow::Error::from)??;
        Ok(())
    }
}

impl Drop for RuntimeRecorder {
    fn drop(&mut self) {
        if let Some(writer) = self.writer.take()
            && let Err(err) = writer.shutdown_blocking()
        {
            warn!("runtime recorder shutdown during drop failed: {err:#}");
        }
    }
}

impl RuntimeRecorderWriter {
    fn shutdown_blocking(mut self) -> anyhow::Result<()> {
        let (ack_tx, ack_rx) = std::sync::mpsc::channel();
        let send_error = self
            .tx
            .send(RuntimeRecorderCommand::Shutdown(ack_tx))
            .err()
            .map(|_| anyhow::anyhow!("runtime recorder writer is already stopped"));
        let flush_error = if send_error.is_none() {
            ack_rx
                .recv_timeout(Duration::from_secs(30))
                .map_err(|err| anyhow::anyhow!("runtime recorder shutdown timed out: {err}"))?
                .map_err(anyhow::Error::msg)
                .err()
        } else {
            None
        };
        let join_error = self.worker.take().and_then(|worker| {
            worker
                .join()
                .err()
                .map(|_| anyhow::anyhow!("runtime recorder writer thread panicked"))
        });
        if let Some(err) = send_error.or(flush_error).or(join_error) {
            return Err(err);
        }
        Ok(())
    }
}

fn run_runtime_recorder_writer(
    rx: Receiver<RuntimeRecorderCommand>,
    config: RuntimeRecorderWriterConfig,
    dropped_lines: Arc<AtomicU64>,
) {
    let mut pending = Vec::with_capacity(RUNTIME_RECORDER_BATCH_LINES);
    loop {
        match rx.recv_timeout(RUNTIME_RECORDER_FLUSH_INTERVAL) {
            Ok(RuntimeRecorderCommand::Record(record)) => {
                pending.push(record);
                if pending.len() >= RUNTIME_RECORDER_BATCH_LINES {
                    flush_runtime_recorder_batch_logged(&mut pending, &config, &dropped_lines);
                }
            }
            Ok(RuntimeRecorderCommand::RecordConfirmed(record, ack)) => {
                pending.push(record);
                let result = flush_runtime_recorder_batch(&mut pending, &config, &dropped_lines)
                    .map_err(|err| format!("{err:#}"));
                let _ = ack.send(result);
            }
            Ok(RuntimeRecorderCommand::Shutdown(ack)) => {
                drop(rx);
                let result = flush_runtime_recorder_batch(&mut pending, &config, &dropped_lines)
                    .map_err(|err| format!("{err:#}"));
                let _ = ack.send(result);
                return;
            }
            Err(RecvTimeoutError::Timeout) => {
                flush_runtime_recorder_batch_logged(&mut pending, &config, &dropped_lines);
            }
            Err(RecvTimeoutError::Disconnected) => {
                flush_runtime_recorder_batch_logged(&mut pending, &config, &dropped_lines);
                break;
            }
        }
    }
}

fn flush_runtime_recorder_batch_logged(
    pending: &mut Vec<RuntimeRecorderRecord>,
    config: &RuntimeRecorderWriterConfig,
    dropped_lines: &AtomicU64,
) {
    if let Err(err) = flush_runtime_recorder_batch(pending, config, dropped_lines) {
        warn!("runtime recorder background flush failed: {err:#}");
    }
}

fn flush_runtime_recorder_batch(
    pending: &mut Vec<RuntimeRecorderRecord>,
    config: &RuntimeRecorderWriterConfig,
    dropped_lines: &AtomicU64,
) -> anyhow::Result<()> {
    let mut json_groups = HashMap::<PathBuf, Vec<String>>::new();
    let mut csv_groups = HashMap::<(PathBuf, String, CsvHeaderPolicy), Vec<Vec<String>>>::new();
    for record in pending.drain(..) {
        match record {
            RuntimeRecorderRecord::JsonLine(record) => {
                json_groups
                    .entry(record.path)
                    .or_default()
                    .push(record.line);
            }
            RuntimeRecorderRecord::CsvRow(record) => {
                csv_groups
                    .entry((record.path, record.header, record.policy))
                    .or_default()
                    .push(record.fields);
            }
        }
    }
    let mut first_error = None;
    for (path, lines) in json_groups {
        if let Err(err) = append_json_lines(&path, &lines) {
            dropped_lines.fetch_add(lines.len() as u64, Ordering::Relaxed);
            warn!(
                "failed to append {} runtime recorder line(s): {err:#}",
                lines.len()
            );
            first_error.get_or_insert(err);
            continue;
        }
        schedule_runtime_path_maintenance(config, path);
    }
    for ((path, header, policy), rows) in csv_groups {
        if let Err(err) = append_csv_rows(&path, &header, &rows, policy) {
            dropped_lines.fetch_add(rows.len() as u64, Ordering::Relaxed);
            warn!(
                "failed to append {} runtime recorder CSV row(s): {err:#}",
                rows.len()
            );
            first_error.get_or_insert(err);
            continue;
        }
        schedule_runtime_path_maintenance(config, path);
    }
    flush_runtime_recorder_drops(&config.slo_dir, dropped_lines);
    if let Some(err) = first_error {
        return Err(err);
    }
    Ok(())
}

fn schedule_runtime_path_maintenance(config: &RuntimeRecorderWriterConfig, path: PathBuf) {
    let budget_root = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."));
    config.maintenance.enqueue(
        path.clone(),
        config.retention,
        budget_root,
        config.budget_bytes,
        vec![path],
        config.slo_dir.clone(),
    );
}

fn flush_runtime_recorder_drops(slo_dir: &Path, dropped_lines: &AtomicU64) {
    let count = dropped_lines.swap(0, Ordering::AcqRel);
    if count == 0 {
        return;
    }
    if let Err(err) = crate::slo::append_feed_observation_jsonl(
        slo_dir,
        "runtime_recorder",
        FeedObservation::dropped(count),
    ) {
        dropped_lines.fetch_add(count, Ordering::Relaxed);
        warn!("failed to record {count} dropped runtime recorder line(s): {err:#}");
    }
}

fn record_runtime_recorder_drop(slo_dir: &Path) -> anyhow::Result<()> {
    crate::slo::append_feed_observation_jsonl(
        slo_dir,
        "runtime_recorder",
        FeedObservation::dropped(1),
    )
}

fn latency_observation(event_time_ms: i64, receive_time_ms: i64) -> FeedObservation {
    let latency_ms = receive_time_ms.saturating_sub(event_time_ms).max(0) as u64;
    FeedObservation::ok(latency_ms)
}

fn append_json_line<T: serde::Serialize>(path: &Path, value: &T) -> anyhow::Result<()> {
    let line = serde_json::to_string(value)?;
    append_json_lines(path, &[line])
}

fn append_json_lines(path: &Path, lines: &[String]) -> anyhow::Result<()> {
    if lines.is_empty() {
        return Ok(());
    }
    trading_infra::storage::managed_csv::with_path_lock(path, || {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let file = OpenOptions::new().create(true).append(true).open(path)?;
        let mut writer = BufWriter::new(file);
        for line in lines {
            writeln!(writer, "{line}")?;
        }
        writer.flush()?;
        Ok(())
    })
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
                error_kind: Some(crate::open_interest::OpenInterestErrorKindV1::Timeout),
                attempts: 3,
                completed_at: Utc.timestamp_millis_opt(2_000).single().unwrap(),
                latency_ms: 3_000,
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

    #[tokio::test]
    async fn async_recorder_flushes_pending_batch_before_shutdown_returns() {
        let suffix = format!(
            "{}_{}",
            std::process::id(),
            Utc::now().timestamp_nanos_opt().unwrap_or_default()
        );
        let mut config = Config::default();
        config.replay.strategy_dir = format!("/tmp/runtime_recorder_async_replay_{suffix}");
        config.slo.artifacts_dir = format!("/tmp/runtime_recorder_async_slo_{suffix}");
        let (maintenance, maintenance_worker) = crate::storage::StorageMaintenance::start(8);
        let mut recorder = RuntimeRecorder::new_async(&config, maintenance.clone());
        let event_time = Utc.timestamp_millis_opt(3_000).single().unwrap();
        let receive_time = Utc.timestamp_millis_opt(3_075).single().unwrap();

        recorder.record_market_stream(
            &MarketStreamMessage::Futures(ContinuousKlineEvent {
                event_type: "continuous_kline".to_string(),
                event_time: event_time.timestamp_millis(),
                pair: "BTCUSDT".to_string(),
                contract_type: "PERPETUAL".to_string(),
                kline: KlinePayload {
                    start_time: 3_000,
                    close_time: 62_999,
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
        recorder.shutdown().await.expect("shutdown recorder");
        maintenance.shutdown().await.expect("shutdown maintenance");
        maintenance_worker.await.expect("join maintenance worker");

        let events = load_replay_events_jsonl(
            &PathBuf::from(&config.replay.strategy_dir).join("runtime_events.jsonl"),
        )
        .expect("flushed replay events");
        let slo = load_feed_observations_jsonl(
            &PathBuf::from(&config.slo.artifacts_dir).join("kline.jsonl"),
        )
        .expect("flushed SLO observations");
        assert_eq!(events.len(), 1);
        assert_eq!(slo, vec![FeedObservation::ok(75)]);
        let _ = std::fs::remove_dir_all(&config.replay.strategy_dir);
        let _ = std::fs::remove_dir_all(&config.slo.artifacts_dir);
    }

    #[tokio::test]
    async fn async_recorder_batches_csv_rows_and_flushes_header_once() {
        let suffix = format!(
            "{}_{}",
            std::process::id(),
            Utc::now().timestamp_nanos_opt().unwrap_or_default()
        );
        let mut config = Config::default();
        config.replay.strategy_dir = format!("/tmp/runtime_recorder_csv_replay_{suffix}");
        config.slo.artifacts_dir = format!("/tmp/runtime_recorder_csv_slo_{suffix}");
        let csv_path = PathBuf::from(format!("/tmp/runtime_recorder_csv_{suffix}/samples.csv"));
        let (maintenance, maintenance_worker) = crate::storage::StorageMaintenance::start(8);
        let mut recorder = RuntimeRecorder::new_async(&config, maintenance.clone());

        for value in ["one", "two"] {
            recorder
                .record_csv_row_confirmed(
                    &csv_path,
                    "schema_version,value",
                    vec!["test.v1".into(), value.into()],
                    CsvHeaderPolicy::WriteIfMissing,
                )
                .expect("queue CSV row");
        }
        recorder.shutdown().await.expect("shutdown recorder");
        maintenance.shutdown().await.expect("shutdown maintenance");
        maintenance_worker.await.expect("join maintenance worker");

        let rows = std::fs::read_to_string(&csv_path).expect("flushed CSV rows");
        assert_eq!(
            rows.lines().collect::<Vec<_>>(),
            vec!["schema_version,value", "test.v1,one", "test.v1,two"]
        );
        let _ = std::fs::remove_dir_all(csv_path.parent().expect("CSV parent"));
        let _ = std::fs::remove_dir_all(&config.replay.strategy_dir);
        let _ = std::fs::remove_dir_all(&config.slo.artifacts_dir);
    }

    #[tokio::test]
    async fn disconnected_async_writer_records_dropped_slo_directly() {
        let suffix = format!(
            "{}_{}",
            std::process::id(),
            Utc::now().timestamp_nanos_opt().unwrap_or_default()
        );
        let mut config = Config::default();
        config.replay.strategy_dir = format!("/tmp/runtime_recorder_dead_replay_{suffix}");
        config.slo.artifacts_dir = format!("/tmp/runtime_recorder_dead_slo_{suffix}");
        let (maintenance, maintenance_worker) = crate::storage::StorageMaintenance::start(8);
        let mut recorder = RuntimeRecorder::new_async(&config, maintenance.clone());
        let writer = recorder.writer.as_mut().expect("async writer");
        let (ack_tx, ack_rx) = std::sync::mpsc::channel();
        writer
            .tx
            .send(RuntimeRecorderCommand::Shutdown(ack_tx))
            .expect("stop writer");
        ack_rx
            .recv_timeout(Duration::from_secs(2))
            .expect("writer shutdown acknowledgement")
            .expect("writer flush");

        let confirmed_error = recorder
            .record_csv_row_confirmed(
                Path::new("/tmp/runtime_recorder_dead_confirmed.csv"),
                "schema_version,value",
                vec!["test.v1".into(), "dropped".into()],
                CsvHeaderPolicy::WriteIfMissing,
            )
            .expect_err("confirmed write must fail after writer shutdown");
        assert!(
            confirmed_error.to_string().contains("disconnected"),
            "unexpected confirmed write error: {confirmed_error:#}"
        );

        recorder.record_market_stream(
            &MarketStreamMessage::Futures(ContinuousKlineEvent {
                event_type: "continuous_kline".to_string(),
                event_time: 4_000,
                pair: "BTCUSDT".to_string(),
                contract_type: "PERPETUAL".to_string(),
                kline: KlinePayload {
                    start_time: 4_000,
                    close_time: 63_999,
                    interval: "1m".to_string(),
                    open: "100".to_string(),
                    close: "101".to_string(),
                    high: "102".to_string(),
                    low: "99".to_string(),
                    volume: "1".to_string(),
                    is_closed: false,
                },
            }),
            Utc.timestamp_millis_opt(4_050).single().unwrap(),
        );

        let slo = load_feed_observations_jsonl(
            &PathBuf::from(&config.slo.artifacts_dir).join("runtime_recorder.jsonl"),
        )
        .expect("disconnected recorder SLO");
        assert_eq!(slo.iter().map(|row| row.dropped_events).sum::<u64>(), 4);
        assert!(recorder.shutdown().await.is_err());
        maintenance.shutdown().await.expect("shutdown maintenance");
        maintenance_worker.await.expect("join maintenance worker");
        let _ = std::fs::remove_dir_all(&config.replay.strategy_dir);
        let _ = std::fs::remove_dir_all(&config.slo.artifacts_dir);
    }
}
