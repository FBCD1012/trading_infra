//! Durable, per-feed raw market journals.
//!
//! A frame is visible to readers only after the containing batch has passed
//! `sync_data`. Incomplete tail bytes are recoverable; corruption of a complete
//! frame is not.

use std::{
    collections::{HashMap, HashSet, VecDeque},
    fs::{self, File, OpenOptions},
    future::Future,
    io::{BufReader, Cursor, Read, Seek, SeekFrom, Write},
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex, OnceLock,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    thread::JoinHandle,
    time::{Duration, Instant},
};

use anyhow::{Context, ensure};
use chrono::{DateTime, Utc};
use flate2::{Compression, read::GzDecoder, write::GzEncoder};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tokio::sync::{Mutex as AsyncMutex, Notify, Semaphore, mpsc, oneshot, watch};
use tokio_tungstenite::tungstenite::Message;
use tracing::{debug, error, info, warn};
use trading_core::market_ingress::{MarketFeedKind, MarketFrameIdentityV1, MarketFrameSourceV1};

use crate::liquidity_wall_storage::available_space_bytes;
use crate::observability::{ProcessIdentity, compute::ThreadCpuTimer};
use crate::websocket_transport::{
    ConnectionEstablishedHook, HeartbeatSettings, ReceiveQueuePolicy,
    connect_binance_websocket_with_heartbeat_settings, notify_connection_established,
};

pub const MARKET_RAW_FRAME_SCHEMA_V1: &str = "market_raw_frame.v1";
const FRAME_MAGIC: &[u8; 8] = b"MKTAPE01";
const FRAME_HEADER_BYTES: usize = 8 + 4 + 4 + 32;
static ARCHIVE_MAINTENANCE_LOCK: OnceLock<Mutex<()>> = OnceLock::new();

#[derive(Debug, Clone)]
pub struct MarketTapeSettings {
    pub root: PathBuf,
    pub enabled_feeds: HashSet<MarketFeedKind>,
    pub commit_interval: Duration,
    pub batch_max_frames: usize,
    pub batch_max_bytes: usize,
    pub per_feed_queue_max_bytes: usize,
    pub max_frame_bytes: usize,
    pub max_uncommitted_age: Duration,
    pub segment_max_bytes: u64,
    pub segment_max_age: Duration,
    pub retention_days: u64,
    pub budget_bytes: u64,
    pub minimum_free_disk_bytes: u64,
}

impl Default for MarketTapeSettings {
    fn default() -> Self {
        Self {
            root: PathBuf::from("artifacts/market_tape_v1"),
            enabled_feeds: MarketFeedKind::ALL.into_iter().collect(),
            commit_interval: Duration::from_millis(5),
            batch_max_frames: 256,
            batch_max_bytes: 1_048_576,
            per_feed_queue_max_bytes: 67_108_864,
            max_frame_bytes: 8_388_608,
            max_uncommitted_age: Duration::from_secs(1),
            segment_max_bytes: 268_435_456,
            segment_max_age: Duration::from_secs(3_600),
            retention_days: 7,
            budget_bytes: 42_949_672_960,
            minimum_free_disk_bytes: 15 * 1024 * 1024 * 1024,
        }
    }
}

impl MarketTapeSettings {
    pub fn validate(&self) -> anyhow::Result<()> {
        ensure!(
            !self.root.as_os_str().is_empty(),
            "market tape root is empty"
        );
        ensure!(
            !self.enabled_feeds.is_empty(),
            "market tape has no enabled feeds"
        );
        ensure!(
            !self.commit_interval.is_zero() && self.commit_interval <= Duration::from_secs(1),
            "market tape commit interval must be in (0, 1s]"
        );
        ensure!(
            (1..=65_536).contains(&self.batch_max_frames),
            "market tape batch_max_frames must be in 1..=65536"
        );
        ensure!(
            self.batch_max_bytes > 0,
            "market tape batch_max_bytes must be positive"
        );
        ensure!(
            self.max_frame_bytes > 0 && self.max_frame_bytes <= self.per_feed_queue_max_bytes,
            "market tape max_frame_bytes must fit the per-feed queue budget"
        );
        ensure!(
            self.batch_max_bytes <= self.per_feed_queue_max_bytes,
            "market tape batch budget must fit the per-feed queue budget"
        );
        ensure!(
            !self.max_uncommitted_age.is_zero(),
            "market tape max_uncommitted_age must be positive"
        );
        ensure!(
            self.segment_max_bytes > 0,
            "market tape segment size must be positive"
        );
        ensure!(
            !self.segment_max_age.is_zero(),
            "market tape segment age must be positive"
        );
        ensure!(
            self.retention_days > 0,
            "market tape retention must be positive"
        );
        ensure!(self.budget_bytes > 0, "market tape budget must be positive");
        Ok(())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MarketRawRecordKindV1 {
    GenerationStarted,
    Data,
    ExternalGap,
    Recovery,
    GenerationEnded,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum RawPayloadKind {
    None,
    Text,
    Binary,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RawMarketPayload {
    None,
    Text(Vec<u8>),
    Binary(Vec<u8>),
}

impl RawMarketPayload {
    fn kind(&self) -> RawPayloadKind {
        match self {
            Self::None => RawPayloadKind::None,
            Self::Text(_) => RawPayloadKind::Text,
            Self::Binary(_) => RawPayloadKind::Binary,
        }
    }

    fn bytes(&self) -> &[u8] {
        match self {
            Self::None => &[],
            Self::Text(bytes) | Self::Binary(bytes) => bytes,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct FrameMetadataV1 {
    schema_version: String,
    kind: MarketRawRecordKindV1,
    feed: MarketFeedKind,
    symbol: String,
    ingress_sequence: Option<u64>,
    connection_generation: u64,
    received_at: Option<DateTime<Utc>>,
    durable_at: DateTime<Utc>,
    source: Option<MarketFrameSourceV1>,
    payload_kind: RawPayloadKind,
    payload_len: usize,
    payload_sha256: String,
    reason: Option<String>,
    service: String,
    session_id: String,
    run_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommittedMarketRawFrame {
    pub kind: MarketRawRecordKindV1,
    pub feed: MarketFeedKind,
    pub symbol: String,
    pub connection_generation: u64,
    pub identity: Option<MarketFrameIdentityV1>,
    pub durable_at: DateTime<Utc>,
    pub source: Option<MarketFrameSourceV1>,
    pub payload: RawMarketPayload,
    pub payload_sha256: String,
    pub reason: Option<String>,
}

/// Read-only research replay of one published, checksum-verified closed segment.
/// This does not open a writer, inspect an active file or advance a consumer.
pub fn visit_archived_market_frames(
    path: &Path,
    feed: MarketFeedKind,
    symbol: &str,
    mut visit: impl FnMut(CommittedMarketRawFrame) -> anyhow::Result<()>,
) -> anyhow::Result<u64> {
    ensure!(
        path.file_name()
            .and_then(|n| n.to_str())
            .is_some_and(|n| n.starts_with("segment-") && n.ends_with(".market-tape-v1.gz")),
        "research replay requires a published closed gzip segment"
    );
    let manifest = read_manifest_for_segment(path)?;
    ensure!(
        manifest.feed == feed && manifest.symbol == symbol,
        "archive identity mismatch"
    );
    ensure!(
        manifest.raw_bytes <= 512 * 1024 * 1024,
        "research segment memory bound exceeded"
    );
    let bytes = load_closed_segment(path)?;
    visit_verified_market_bytes(bytes, feed, symbol, &mut visit)
}

fn visit_verified_market_bytes(
    bytes: Vec<u8>,
    feed: MarketFeedKind,
    symbol: &str,
    visit: &mut impl FnMut(CommittedMarketRawFrame) -> anyhow::Result<()>,
) -> anyhow::Result<u64> {
    let mut cursor = Cursor::new(bytes);
    let limit = cursor.get_ref().len() as u64;
    let mut previous = 0;
    let mut count = 0;
    while cursor.position() < limit {
        let offset = cursor.position();
        let (record, next) = read_complete_frame_at(&mut cursor, offset, limit, 8 * 1024 * 1024)?;
        ensure!(
            record.feed == feed && record.symbol == symbol,
            "archive frame identity mismatch"
        );
        if let Some(id) = &record.identity {
            ensure!(
                id.ingress_sequence > previous,
                "archive ingress sequence not increasing"
            );
            previous = id.ingress_sequence;
        }
        visit(record)?;
        count += 1;
        cursor.set_position(next);
    }
    Ok(count)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MarketTapeStreamHealthSnapshot {
    pub feed: MarketFeedKind,
    pub symbol: String,
    pub received_sequence: u64,
    pub durable_sequence: u64,
    pub consumed_sequence: u64,
    pub consumer_lag_frames: u64,
    pub consumer_lag_ms: Option<u64>,
    pub writer_queue_bytes: u64,
    pub writer_queue_high_water_bytes: u64,
    pub uncommitted_events: u64,
    pub oldest_uncommitted_age_ms: Option<u64>,
    pub last_commit_latency_us: u64,
    pub deadline_breaches: u64,
    pub deadline_degraded: bool,
    pub last_deadline_breach_age_us: Option<u64>,
    pub last_commit_oldest_age_us: u64,
    pub max_commit_oldest_age_us: u64,
    pub last_commit_batch_frames: u64,
    pub last_commit_batch_bytes: u64,
    pub last_commit_collect_us: u64,
    pub last_commit_collect_cpu_us: Option<u64>,
    pub last_commit_rotate_us: u64,
    pub last_commit_rotate_cpu_us: Option<u64>,
    pub last_commit_write_us: u64,
    pub last_commit_write_cpu_us: Option<u64>,
    pub last_commit_sync_us: u64,
    pub last_commit_sync_cpu_us: Option<u64>,
    pub last_commit_bookkeeping_us: u64,
    pub last_commit_bookkeeping_cpu_us: Option<u64>,
    pub last_commit_thread_cpu_us: Option<u64>,
    pub backpressure_failures: u64,
    pub write_errors: u64,
    pub sync_errors: u64,
    pub archive_errors: u64,
    pub shutdown_errors: u64,
    pub recovered_truncated_bytes: u64,
    pub external_gaps: u64,
    pub recoveries: u64,
    pub duplicate_frames: u64,
    pub parse_rejections: u64,
    pub active_segment_epoch: u64,
    pub compression_backlog: u64,
    pub active_segment_bytes: u64,
    pub fatal_error: Option<String>,
    pub active_path: PathBuf,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MarketTapeHealthSnapshot {
    pub streams: Vec<MarketTapeStreamHealthSnapshot>,
    pub available_disk_bytes: Option<u64>,
    pub budget_bytes: u64,
    pub minimum_free_disk_bytes: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct StreamKey {
    feed: MarketFeedKind,
    symbol: String,
}

struct SetInner {
    settings: MarketTapeSettings,
    identity: ProcessIdentity,
    streams: Mutex<HashMap<StreamKey, Arc<StreamState>>>,
}

#[derive(Clone)]
pub struct MarketTapeSet {
    inner: Arc<SetInner>,
}

impl std::fmt::Debug for MarketTapeSet {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MarketTapeSet")
            .field("root", &self.inner.settings.root)
            .finish_non_exhaustive()
    }
}

pub struct MarketTapeGuard {
    inner: Arc<SetInner>,
    shutdown: bool,
}

impl MarketTapeSet {
    pub fn open(
        settings: MarketTapeSettings,
        process_identity: ProcessIdentity,
    ) -> anyhow::Result<(Self, MarketTapeGuard)> {
        settings.validate()?;
        fs::create_dir_all(&settings.root).with_context(|| {
            format!(
                "failed to create market tape root {}",
                settings.root.display()
            )
        })?;
        cleanup_expired_verified_segments(&settings.root, settings.retention_days)?;
        let available = available_space_bytes(&settings.root)?;
        ensure!(
            available >= settings.minimum_free_disk_bytes,
            "market tape available disk {} bytes is below required {} bytes",
            available,
            settings.minimum_free_disk_bytes
        );
        let used = directory_size(&settings.root)?;
        ensure!(
            used <= settings.budget_bytes,
            "market tape uses {} bytes, above configured budget {} bytes; refusing to delete unexpired data",
            used,
            settings.budget_bytes
        );
        let inner = Arc::new(SetInner {
            settings,
            identity: process_identity,
            streams: Mutex::new(HashMap::new()),
        });
        Ok((
            Self {
                inner: inner.clone(),
            },
            MarketTapeGuard {
                inner,
                shutdown: false,
            },
        ))
    }

    pub fn ingress(
        &self,
        feed: MarketFeedKind,
        symbol: impl AsRef<str>,
    ) -> anyhow::Result<MarketTapeIngress> {
        Ok(MarketTapeIngress {
            state: self.stream(feed, symbol.as_ref())?,
        })
    }

    pub fn reader(
        &self,
        feed: MarketFeedKind,
        symbol: impl AsRef<str>,
    ) -> anyhow::Result<MarketTapeReader> {
        let state = self.stream(feed, symbol.as_ref())?;
        MarketTapeReader::open(state)
    }

    pub fn health_snapshot(&self) -> MarketTapeHealthSnapshot {
        let streams = self.inner.streams.lock().unwrap();
        let mut snapshots = streams
            .values()
            .map(|stream| stream.snapshot())
            .collect::<Vec<_>>();
        snapshots.sort_by_key(|snapshot| (snapshot.feed.as_str(), snapshot.symbol.clone()));
        MarketTapeHealthSnapshot {
            streams: snapshots,
            available_disk_bytes: available_space_bytes(&self.inner.settings.root).ok(),
            budget_bytes: self.inner.settings.budget_bytes,
            minimum_free_disk_bytes: self.inner.settings.minimum_free_disk_bytes,
        }
    }

    pub fn feed_enabled(&self, feed: MarketFeedKind) -> bool {
        self.inner.settings.enabled_feeds.contains(&feed)
    }

    fn stream(&self, feed: MarketFeedKind, symbol: &str) -> anyhow::Result<Arc<StreamState>> {
        ensure!(
            self.inner.settings.enabled_feeds.contains(&feed),
            "market tape feed {} is disabled",
            feed.as_str()
        );
        let symbol = symbol.trim().to_ascii_uppercase();
        ensure!(!symbol.is_empty(), "market tape symbol is empty");
        let key = StreamKey { feed, symbol };
        let mut streams = self.inner.streams.lock().unwrap();
        if let Some(stream) = streams.get(&key) {
            stream.check_healthy()?;
            return Ok(stream.clone());
        }
        let stream = StreamState::open(
            &self.inner.settings,
            &self.inner.identity,
            key.feed,
            &key.symbol,
        )?;
        streams.insert(key, stream.clone());
        Ok(stream)
    }
}

#[derive(Debug, Clone)]
pub struct MarketTapeIngress {
    state: Arc<StreamState>,
}

impl MarketTapeIngress {
    pub async fn start_generation(&self) -> anyhow::Result<u64> {
        self.state.check_healthy()?;
        let generation = self.state.next_generation.fetch_add(1, Ordering::SeqCst);
        self.state
            .current_generation
            .store(generation, Ordering::SeqCst);
        self.state
            .commit_control(MarketRawRecordKindV1::GenerationStarted, generation, None)
            .await?;
        Ok(generation)
    }

    pub async fn append(
        &self,
        generation: u64,
        received_at: DateTime<Utc>,
        source: MarketFrameSourceV1,
        payload: RawMarketPayload,
    ) -> anyhow::Result<MarketFrameIdentityV1> {
        let pending = self
            .enqueue(generation, received_at, source, payload)
            .await?;
        pending.committed().await
    }

    /// Enqueue a raw frame without waiting for disk synchronization. The
    /// returned receipt can be awaited by callers that need a per-frame commit
    /// barrier; normal business consumers should instead read the committed
    /// tape through `MarketTapeReader`.
    pub async fn enqueue(
        &self,
        generation: u64,
        received_at: DateTime<Utc>,
        source: MarketFrameSourceV1,
        payload: RawMarketPayload,
    ) -> anyhow::Result<PendingMarketFrame> {
        // Sequence allocation and writer admission must share one order. Live
        // WebSocket frames and REST recovery frames can arrive on different
        // Tokio worker threads; assigning the sequence before an async budget
        // wait allowed N+1 to reach the writer before N.
        let _ingress_order = self.state.ingress_order.lock().await;
        self.state.check_healthy()?;
        ensure!(generation > 0, "market tape generation must be positive");
        ensure!(
            payload.bytes().len() <= self.state.settings.max_frame_bytes,
            "market tape frame exceeds max_frame_bytes"
        );
        let sequence = self.state.received_sequence.fetch_add(1, Ordering::SeqCst) + 1;
        let identity = MarketFrameIdentityV1::new(
            self.state.feed,
            self.state.symbol.clone(),
            sequence,
            generation,
            received_at,
        )?;
        let completion = self
            .state
            .enqueue_data(identity.clone(), source, payload)
            .await?;
        Ok(PendingMarketFrame {
            identity,
            completion,
        })
    }

    pub async fn external_gap(
        &self,
        generation: u64,
        reason: impl Into<String>,
    ) -> anyhow::Result<()> {
        self.state
            .commit_control(
                MarketRawRecordKindV1::ExternalGap,
                generation,
                Some(reason.into()),
            )
            .await
    }

    pub async fn recovery(&self, generation: u64, reason: impl Into<String>) -> anyhow::Result<()> {
        self.state
            .commit_control(
                MarketRawRecordKindV1::Recovery,
                generation,
                Some(reason.into()),
            )
            .await
    }

    pub async fn end_generation(
        &self,
        generation: u64,
        reason: impl Into<String>,
    ) -> anyhow::Result<()> {
        self.state
            .commit_control(
                MarketRawRecordKindV1::GenerationEnded,
                generation,
                Some(reason.into()),
            )
            .await?;
        let _ = self.state.current_generation.compare_exchange(
            generation,
            0,
            Ordering::SeqCst,
            Ordering::SeqCst,
        );
        Ok(())
    }

    pub fn active_path(&self) -> &Path {
        &self.state.active_path
    }

    pub fn recovered_truncated_bytes(&self) -> u64 {
        self.state.recovered_truncated_bytes.load(Ordering::Relaxed)
    }

    pub fn durable_sequence(&self) -> u64 {
        self.state.durable_sequence.load(Ordering::Acquire)
    }

    pub fn record_duplicate(&self) {
        self.state.duplicate_frames.fetch_add(1, Ordering::Relaxed);
    }

    pub async fn append_recovery_payloads(
        &self,
        source: MarketFrameSourceV1,
        payloads: Vec<(DateTime<Utc>, RawMarketPayload)>,
        reason: impl Into<String>,
    ) -> anyhow::Result<Option<MarketFrameIdentityV1>> {
        ensure!(
            source != MarketFrameSourceV1::WebSocket,
            "recovery payloads require a REST recovery source"
        );
        if payloads.is_empty() {
            return Ok(None);
        }
        let active = self.state.current_generation.load(Ordering::Acquire);
        let detached = active == 0;
        let generation = if detached {
            let generation = self.state.next_generation.fetch_add(1, Ordering::SeqCst);
            self.state
                .commit_control(MarketRawRecordKindV1::GenerationStarted, generation, None)
                .await?;
            generation
        } else {
            active
        };
        self.recovery(generation, reason).await?;
        let mut receipts = Vec::with_capacity(payloads.len());
        for (received_at, payload) in payloads {
            receipts.push(
                self.enqueue(generation, received_at, source, payload)
                    .await?,
            );
        }
        let mut last = None;
        for receipt in receipts {
            last = Some(receipt.committed().await?);
        }
        if detached {
            self.end_generation(generation, "detached recovery complete")
                .await?;
        }
        Ok(last)
    }

    pub async fn wait_consumed_at_least(&self, sequence: u64) -> anyhow::Result<()> {
        loop {
            self.state.check_healthy()?;
            if self.state.consumed_sequence.load(Ordering::Acquire) >= sequence {
                return Ok(());
            }
            let notified = self.state.notify.notified();
            if self.state.consumed_sequence.load(Ordering::Acquire) >= sequence {
                return Ok(());
            }
            notified.await;
        }
    }

    async fn wait_committed_after(&self, sequence: u64) -> anyhow::Result<u64> {
        loop {
            self.state.check_healthy()?;
            let durable = self.durable_sequence();
            if durable > sequence {
                return Ok(durable);
            }
            let notified = self.state.notify.notified();
            if self.durable_sequence() > sequence {
                continue;
            }
            notified.await;
        }
    }
}

pub struct PendingMarketFrame {
    identity: MarketFrameIdentityV1,
    completion: oneshot::Receiver<Result<(), String>>,
}

impl PendingMarketFrame {
    pub fn identity(&self) -> &MarketFrameIdentityV1 {
        &self.identity
    }

    pub async fn committed(self) -> anyhow::Result<MarketFrameIdentityV1> {
        match self.completion.await {
            Ok(Ok(())) => Ok(self.identity),
            Ok(Err(error)) => anyhow::bail!(error),
            Err(_) => anyhow::bail!("market tape writer stopped before committing frame"),
        }
    }
}

pub struct MarketTapeReader {
    state: Arc<StreamState>,
    file: File,
    offset: u64,
    checkpoint_sequence: u64,
    persisted_checkpoint_sequence: u64,
    active_epoch: u64,
    closed_segments: VecDeque<PathBuf>,
    closed_cursor: Option<Cursor<Vec<u8>>>,
    last_delivered_generation: Option<u64>,
    pending_generation_transition: Option<(u64, u64)>,
}

impl std::fmt::Debug for MarketTapeReader {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MarketTapeReader")
            .field("feed", &self.state.feed)
            .field("symbol", &self.state.symbol)
            .field("offset", &self.offset)
            .finish()
    }
}

impl MarketTapeReader {
    fn open(state: Arc<StreamState>) -> anyhow::Result<Self> {
        let active_file_guard = state.active_file_lock.lock().unwrap();
        let active_epoch = state.active_epoch.load(Ordering::Acquire);
        let file = OpenOptions::new()
            .read(true)
            .open(&state.active_path)
            .with_context(|| {
                format!(
                    "failed to open market tape reader {}",
                    state.active_path.display()
                )
            })?;
        let checkpoint_sequence = read_checkpoint(&state.checkpoint_path)?;
        ensure!(
            checkpoint_sequence <= state.durable_sequence.load(Ordering::Acquire),
            "market tape checkpoint is ahead of durable sequence"
        );
        let can_resume_recovered_active = checkpoint_sequence == state.recovered_sequence
            && active_epoch == state.recovered_active_epoch;
        let initial_offset = if can_resume_recovered_active {
            state.recovered_active_resume_offset
        } else {
            0
        };
        let (closed_segments, last_delivered_generation) = if can_resume_recovered_active {
            (
                VecDeque::new(),
                if state.recovered_last_data_generation > 0 {
                    Some(state.recovered_last_data_generation)
                } else {
                    (state.recovered_sequence > 0).then_some(0)
                },
            )
        } else {
            closed_segments_after_checkpoint(
                state
                    .active_path
                    .parent()
                    .context("market tape stream has no directory")?,
                state.feed,
                &state.symbol,
                state.settings.max_frame_bytes,
                checkpoint_sequence,
            )?
        };
        state
            .consumed_sequence
            .store(checkpoint_sequence, Ordering::Relaxed);
        state.reader_opened.store(true, Ordering::Release);
        drop(active_file_guard);
        Ok(Self {
            state,
            file,
            offset: initial_offset,
            checkpoint_sequence,
            persisted_checkpoint_sequence: checkpoint_sequence,
            active_epoch,
            closed_segments,
            closed_cursor: None,
            last_delivered_generation,
            pending_generation_transition: None,
        })
    }

    pub async fn next_committed(&mut self) -> anyhow::Result<Option<CommittedMarketRawFrame>> {
        loop {
            let Some(record) = self.next_record().await? else {
                return Ok(None);
            };
            if record.kind == MarketRawRecordKindV1::Data {
                let generation = record.connection_generation;
                let sequence = record
                    .identity
                    .as_ref()
                    .context("durable data frame is missing identity")?
                    .ingress_sequence;
                if sequence <= self.checkpoint_sequence {
                    self.last_delivered_generation = Some(generation);
                    if sequence == self.checkpoint_sequence {
                        self.state.consumed_received_at_ms.store(
                            u64::try_from(
                                record
                                    .identity
                                    .as_ref()
                                    .expect("data identity checked above")
                                    .received_at
                                    .timestamp_millis(),
                            )
                            .unwrap_or(0),
                            Ordering::Release,
                        );
                    }
                    continue;
                }
                if let Some(previous) = self.last_delivered_generation.replace(generation)
                    && previous != generation
                {
                    self.pending_generation_transition = Some((previous, generation));
                }
                return Ok(Some(record));
            }
        }
    }

    /// Return every committed protocol record from the reader's durable resume
    /// cursor, including generation and gap boundaries. Downstream attribution
    /// logic uses this to prevent state from crossing an observed transport gap.
    pub async fn next_record(&mut self) -> anyhow::Result<Option<CommittedMarketRawFrame>> {
        loop {
            if let Some(cursor) = self.closed_cursor.as_mut() {
                if cursor.position() < cursor.get_ref().len() as u64 {
                    let offset = cursor.position();
                    let limit = cursor.get_ref().len() as u64;
                    let (record, next) = read_complete_frame_at(
                        cursor,
                        offset,
                        limit,
                        self.state.settings.max_frame_bytes,
                    )?;
                    cursor.set_position(next);
                    return Ok(Some(record));
                }
                self.closed_cursor = None;
            }
            if let Some(path) = self.closed_segments.pop_front() {
                self.closed_cursor = Some(Cursor::new(load_closed_segment(&path)?));
                continue;
            }
            let epoch_before = self.state.active_epoch.load(Ordering::Acquire);
            if self.active_epoch != epoch_before {
                let active_file_guard = self.state.active_file_lock.lock().unwrap();
                let active_epoch = self.state.active_epoch.load(Ordering::Acquire);
                self.file = OpenOptions::new()
                    .read(true)
                    .open(&self.state.active_path)
                    .with_context(|| {
                        format!(
                            "failed to reopen rotated market tape {}",
                            self.state.active_path.display()
                        )
                    })?;
                self.offset = 0;
                self.active_epoch = active_epoch;
                drop(active_file_guard);
                continue;
            }
            let durable_offset = self.state.durable_offset.load(Ordering::Acquire);
            let epoch_after = self.state.active_epoch.load(Ordering::Acquire);
            if epoch_before != epoch_after {
                continue;
            }
            if self.offset < durable_offset {
                let (record, next) = read_complete_frame_at(
                    &mut self.file,
                    self.offset,
                    durable_offset,
                    self.state.settings.max_frame_bytes,
                )?;
                self.offset = next;
                return Ok(Some(record));
            }

            if self.state.closed.load(Ordering::Acquire) {
                return Ok(None);
            }
            let notified = self.state.notify.notified();
            if self.active_epoch != self.state.active_epoch.load(Ordering::Acquire) {
                continue;
            }
            if self.offset < self.state.durable_offset.load(Ordering::Acquire) {
                continue;
            }
            notified.await;
        }
    }

    pub fn ack_consumed(&mut self, identity: &MarketFrameIdentityV1) -> anyhow::Result<()> {
        ensure!(
            identity.feed == self.state.feed,
            "market tape checkpoint feed mismatch"
        );
        ensure!(
            identity.symbol == self.state.symbol,
            "market tape checkpoint symbol mismatch"
        );
        ensure!(
            identity.ingress_sequence >= self.checkpoint_sequence,
            "market tape checkpoint cannot move backwards"
        );
        self.checkpoint_sequence = identity.ingress_sequence;
        self.state
            .consumed_sequence
            .store(identity.ingress_sequence, Ordering::Release);
        self.state.consumed_received_at_ms.store(
            u64::try_from(identity.received_at.timestamp_millis()).unwrap_or(0),
            Ordering::Release,
        );
        self.state.notify.notify_waiters();
        Ok(())
    }

    pub fn flush_checkpoint(&mut self) -> anyhow::Result<()> {
        if self.checkpoint_sequence == self.persisted_checkpoint_sequence {
            return Ok(());
        }
        persist_checkpoint(&self.state.checkpoint_path, self.checkpoint_sequence)?;
        self.persisted_checkpoint_sequence = self.checkpoint_sequence;
        Ok(())
    }

    fn take_generation_transition(&mut self) -> Option<(u64, u64)> {
        self.pending_generation_transition.take()
    }
}

/// One connection attempt for a journaled Binance stream. Existing committed
/// backlog is replayed before the live socket is opened. Live business frames
/// are enqueued in bounded batches, synchronized by the tape writer, read back
/// from the committed tape, and only then handed to the parser/consumer.
pub async fn subscribe_journaled_binance_stream<F, Fut, B, BFut>(
    url: &str,
    ingress: &MarketTapeIngress,
    reader: &mut MarketTapeReader,
    idle_timeout: Duration,
    proxy_url: Option<&str>,
    connected_hook: Option<&ConnectionEstablishedHook>,
    mut heartbeat_settings: HeartbeatSettings,
    mut shutdown: Option<&mut watch::Receiver<bool>>,
    mut generation_boundary: B,
    mut consume: F,
) -> anyhow::Result<()>
where
    F: FnMut(CommittedMarketRawFrame) -> Fut,
    Fut: Future<Output = anyhow::Result<()>>,
    B: FnMut(u64, u64) -> BFut,
    BFut: Future<Output = anyhow::Result<()>>,
{
    replay_committed_backlog(ingress, reader, &mut generation_boundary, &mut consume).await?;

    let generation = ingress.start_generation().await?;
    heartbeat_settings.receive_queue_policy = ReceiveQueuePolicy::Backpressure;
    let connect = connect_binance_websocket_with_heartbeat_settings(
        url,
        proxy_url,
        idle_timeout,
        heartbeat_settings,
        connected_hook,
    );
    tokio::pin!(connect);
    let connection = match shutdown.as_mut() {
        Some(shutdown_rx) => tokio::select! {
            biased;
            changed = shutdown_rx.changed() => {
                if changed.is_err() || *shutdown_rx.borrow() {
                    ingress.end_generation(generation, "shutdown during websocket connect").await?;
                    return Ok(());
                }
                connect.await
            }
            result = &mut connect => result,
        },
        None => connect.await,
    };
    let mut socket = match connection {
        Ok(socket) => socket,
        Err(error) => {
            let reason = format!("websocket connect failed: {error:#}");
            let _ = ingress.external_gap(generation, reason.clone()).await;
            let _ = ingress.end_generation(generation, reason).await;
            return Err(error);
        }
    };
    notify_connection_established(connected_hook);

    let outcome: anyhow::Result<()> = async {
        loop {
            let committed = ingress.durable_sequence();
            if committed > reader.checkpoint_sequence {
                consume_through(reader, committed, &mut generation_boundary, &mut consume).await?;
                continue;
            }
            let next = match shutdown.as_mut() {
                Some(shutdown_rx) => {
                    tokio::select! {
                        biased;
                        changed = shutdown_rx.changed() => {
                            if changed.is_err() || *shutdown_rx.borrow() {
                                socket.request_stop();
                                while let Some(first) = socket.next_message().await? {
                                    let batch = drain_ready_batch(first, &mut socket, ingress)?;
                                    persist_received_batch(
                                        ingress,
                                        reader,
                                        generation,
                                        batch,
                                        &mut generation_boundary,
                                        &mut consume,
                                    ).await?;
                                }
                                break Ok(());
                            }
                            continue;
                        }
                        committed = ingress.wait_committed_after(reader.checkpoint_sequence) => {
                            consume_through(reader, committed?, &mut generation_boundary, &mut consume).await?;
                            continue;
                        }
                        next = socket.next_message() => next,
                    }
                }
                None => {
                    tokio::select! {
                        committed = ingress.wait_committed_after(reader.checkpoint_sequence) => {
                            consume_through(reader, committed?, &mut generation_boundary, &mut consume).await?;
                            continue;
                        }
                        next = socket.next_message() => next,
                    }
                }
            };
            let Some(first) = next? else {
                anyhow::bail!("journaled websocket stream ended");
            };
            let batch = drain_ready_batch(first, &mut socket, ingress)?;
            persist_received_batch(
                ingress,
                reader,
                generation,
                batch,
                &mut generation_boundary,
                &mut consume,
            )
            .await?;
        }
    }
    .await;

    match outcome {
        Ok(()) => {
            ingress.end_generation(generation, "stream ended").await?;
            Ok(())
        }
        Err(error) => {
            let reason = format!("journaled stream gap: {error:#}");
            let _ = ingress.external_gap(generation, reason.clone()).await;
            let _ = ingress.end_generation(generation, reason).await;
            Err(error)
        }
    }
}

fn drain_ready_batch(
    first: crate::websocket_transport::ReceivedWebSocketMessage,
    socket: &mut crate::websocket_transport::HeartbeatWebSocket,
    ingress: &MarketTapeIngress,
) -> anyhow::Result<Vec<(DateTime<Utc>, RawMarketPayload)>> {
    let mut batch = Vec::with_capacity(ingress.state.settings.batch_max_frames);
    let mut batch_bytes = 0_usize;
    push_received_payload(&mut batch, &mut batch_bytes, first)?;
    while batch.len() < ingress.state.settings.batch_max_frames
        && batch_bytes < ingress.state.settings.batch_max_bytes
    {
        let Some(received) = socket.try_next_message()? else {
            break;
        };
        let frame_bytes = received.message.len();
        if batch_bytes.saturating_add(frame_bytes) > ingress.state.settings.batch_max_bytes {
            // This frame is already removed from the transport queue; include
            // it rather than silently dropping it, then end the current batch.
            push_received_payload(&mut batch, &mut batch_bytes, received)?;
            break;
        }
        push_received_payload(&mut batch, &mut batch_bytes, received)?;
    }
    Ok(batch)
}

async fn persist_received_batch<F, Fut, B, BFut>(
    ingress: &MarketTapeIngress,
    reader: &mut MarketTapeReader,
    generation: u64,
    batch: Vec<(DateTime<Utc>, RawMarketPayload)>,
    generation_boundary: &mut B,
    consume: &mut F,
) -> anyhow::Result<()>
where
    F: FnMut(CommittedMarketRawFrame) -> Fut,
    Fut: Future<Output = anyhow::Result<()>>,
    B: FnMut(u64, u64) -> BFut,
    BFut: Future<Output = anyhow::Result<()>>,
{
    let mut receipts = Vec::with_capacity(batch.len());
    for (received_at, payload) in batch {
        receipts.push(
            ingress
                .enqueue(
                    generation,
                    received_at,
                    MarketFrameSourceV1::WebSocket,
                    payload,
                )
                .await?,
        );
    }
    let mut last_sequence = reader.checkpoint_sequence;
    for receipt in receipts {
        last_sequence = receipt.committed().await?.ingress_sequence;
    }
    if last_sequence > reader.checkpoint_sequence {
        consume_through(reader, last_sequence, generation_boundary, consume).await?;
    }
    Ok(())
}

async fn replay_committed_backlog<F, Fut, B, BFut>(
    ingress: &MarketTapeIngress,
    reader: &mut MarketTapeReader,
    generation_boundary: &mut B,
    consume: &mut F,
) -> anyhow::Result<()>
where
    F: FnMut(CommittedMarketRawFrame) -> Fut,
    Fut: Future<Output = anyhow::Result<()>>,
    B: FnMut(u64, u64) -> BFut,
    BFut: Future<Output = anyhow::Result<()>>,
{
    let target = ingress.durable_sequence();
    if target > reader.checkpoint_sequence {
        consume_through(reader, target, generation_boundary, consume).await?;
    }
    Ok(())
}

async fn consume_through<F, Fut, B, BFut>(
    reader: &mut MarketTapeReader,
    target_sequence: u64,
    generation_boundary: &mut B,
    consume: &mut F,
) -> anyhow::Result<()>
where
    F: FnMut(CommittedMarketRawFrame) -> Fut,
    Fut: Future<Output = anyhow::Result<()>>,
    B: FnMut(u64, u64) -> BFut,
    BFut: Future<Output = anyhow::Result<()>>,
{
    while reader.checkpoint_sequence < target_sequence {
        let frame = reader
            .next_committed()
            .await?
            .context("market tape closed before committed backlog was consumed")?;
        let identity = frame
            .identity
            .clone()
            .context("market tape data frame has no identity")?;
        if let Some((previous, current)) = reader.take_generation_transition() {
            generation_boundary(previous, current).await?;
        }
        if let Err(error) = consume(frame).await {
            reader
                .state
                .parse_rejections
                .fetch_add(1, Ordering::Relaxed);
            return Err(error);
        }
        reader.ack_consumed(&identity)?;
    }
    reader.flush_checkpoint()?;
    Ok(())
}

fn push_received_payload(
    batch: &mut Vec<(DateTime<Utc>, RawMarketPayload)>,
    batch_bytes: &mut usize,
    received: crate::websocket_transport::ReceivedWebSocketMessage,
) -> anyhow::Result<()> {
    let payload = match received.message {
        Message::Text(text) => RawMarketPayload::Text(text.as_bytes().to_vec()),
        Message::Binary(bytes) => RawMarketPayload::Binary(bytes.to_vec()),
        Message::Close(frame) => anyhow::bail!("journaled websocket closed: {frame:?}"),
        other => anyhow::bail!("unexpected business websocket frame: {other:?}"),
    };
    *batch_bytes = batch_bytes.saturating_add(payload.bytes().len());
    batch.push((received.received_at, payload));
    Ok(())
}

struct StreamState {
    settings: MarketTapeSettings,
    feed: MarketFeedKind,
    symbol: String,
    active_path: PathBuf,
    checkpoint_path: PathBuf,
    // Data commands consume `command_budget`; the channel reserves one extra
    // slot so Abort/Shutdown can always wake a full or idle writer.
    sender: mpsc::Sender<WriterCommand>,
    command_budget: Arc<Semaphore>,
    byte_budget: Arc<Semaphore>,
    notify: Notify,
    join: Mutex<Option<JoinHandle<()>>>,
    received_sequence: AtomicU64,
    durable_sequence: AtomicU64,
    consumed_sequence: AtomicU64,
    durable_received_at_ms: AtomicU64,
    durable_generation: AtomicU64,
    durable_data_generation: AtomicU64,
    consumed_received_at_ms: AtomicU64,
    durable_offset: AtomicU64,
    next_generation: AtomicU64,
    recovered_sequence: u64,
    recovered_active_epoch: u64,
    recovered_active_resume_offset: u64,
    recovered_last_data_generation: u64,
    current_generation: AtomicU64,
    queue_bytes: AtomicU64,
    queue_high_water_bytes: AtomicU64,
    uncommitted_events: AtomicU64,
    oldest_uncommitted_epoch_ms: AtomicU64,
    last_commit_latency_us: AtomicU64,
    deadline_breaches: AtomicU64,
    deadline_degraded: AtomicBool,
    last_deadline_breach_age_us: AtomicU64,
    last_commit_oldest_age_us: AtomicU64,
    max_commit_oldest_age_us: AtomicU64,
    last_commit_batch_frames: AtomicU64,
    last_commit_batch_bytes: AtomicU64,
    last_commit_collect_us: AtomicU64,
    last_commit_collect_cpu_us: AtomicU64,
    last_commit_rotate_us: AtomicU64,
    last_commit_rotate_cpu_us: AtomicU64,
    last_commit_write_us: AtomicU64,
    last_commit_write_cpu_us: AtomicU64,
    last_commit_sync_us: AtomicU64,
    last_commit_sync_cpu_us: AtomicU64,
    last_commit_bookkeeping_us: AtomicU64,
    last_commit_bookkeeping_cpu_us: AtomicU64,
    last_commit_thread_cpu_us: AtomicU64,
    backpressure_failures: AtomicU64,
    write_errors: AtomicU64,
    sync_errors: AtomicU64,
    archive_errors: AtomicU64,
    shutdown_errors: AtomicU64,
    recovered_truncated_bytes: AtomicU64,
    external_gaps: AtomicU64,
    recoveries: AtomicU64,
    duplicate_frames: AtomicU64,
    parse_rejections: AtomicU64,
    active_epoch: AtomicU64,
    compression_backlog: AtomicU64,
    archive_jobs: Mutex<Vec<JoinHandle<anyhow::Result<()>>>>,
    active_file_lock: Mutex<()>,
    ingress_order: AsyncMutex<()>,
    fatal_error: Mutex<Option<String>>,
    closed: AtomicBool,
    reader_opened: AtomicBool,
    process_identity: ProcessIdentity,
    #[cfg(test)]
    fail_next_sync_for_test: AtomicBool,
    #[cfg(test)]
    shutdown_after_drain_check: Mutex<Option<Box<dyn FnOnce() + Send>>>,
}

impl std::fmt::Debug for StreamState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("StreamState")
            .field("feed", &self.feed)
            .field("symbol", &self.symbol)
            .field("active_path", &self.active_path)
            .finish_non_exhaustive()
    }
}

impl StreamState {
    fn open(
        settings: &MarketTapeSettings,
        identity: &ProcessIdentity,
        feed: MarketFeedKind,
        symbol: &str,
    ) -> anyhow::Result<Arc<Self>> {
        let directory = settings.root.join(feed.as_str()).join(symbol);
        fs::create_dir_all(&directory).with_context(|| {
            format!(
                "failed to create market tape stream directory {}",
                directory.display()
            )
        })?;
        let active_path = directory.join("active.market-tape-v1");
        let checkpoint_path = directory.join("consumer.checkpoint");
        let closed_scan = scan_closed_segments(&directory, feed, symbol, settings.max_frame_bytes)?;
        let mut file = OpenOptions::new()
            .create(true)
            .read(true)
            .write(true)
            .open(&active_path)
            .with_context(|| format!("failed to open market tape {}", active_path.display()))?;
        let scan = scan_and_recover(
            &mut file,
            feed,
            symbol,
            settings.max_frame_bytes,
            closed_scan.last_sequence,
            closed_scan.last_generation,
            closed_scan.last_received_at_ms,
            closed_scan.last_data_generation,
        )?;
        file.seek(SeekFrom::Start(scan.valid_bytes))?;
        let checkpoint_sequence = read_checkpoint(&checkpoint_path)?;
        ensure!(
            checkpoint_sequence <= scan.last_sequence,
            "market tape checkpoint is ahead of durable sequence"
        );

        let command_capacity = settings.batch_max_frames.saturating_mul(8).clamp(8, 65_536);
        let (sender, receiver) = mpsc::channel(command_capacity.saturating_add(1));
        const LEGACY_RECOVERY_GENERATION_FLOOR: u64 = 1_u64 << 62;
        let next_generation = if scan.last_generation > 0 {
            scan.last_generation.saturating_add(1)
        } else if scan.last_sequence > 0 {
            LEGACY_RECOVERY_GENERATION_FLOOR.saturating_add(now_epoch_ms())
        } else {
            1
        };
        let recovered_active_epoch = closed_scan.max_segment_epoch.saturating_add(1).max(1);
        let state = Arc::new(Self {
            settings: settings.clone(),
            feed,
            symbol: symbol.to_string(),
            active_path,
            checkpoint_path: checkpoint_path.clone(),
            sender,
            command_budget: Arc::new(Semaphore::new(command_capacity)),
            byte_budget: Arc::new(Semaphore::new(settings.per_feed_queue_max_bytes)),
            notify: Notify::new(),
            join: Mutex::new(None),
            received_sequence: AtomicU64::new(scan.last_sequence),
            durable_sequence: AtomicU64::new(scan.last_sequence),
            consumed_sequence: AtomicU64::new(checkpoint_sequence),
            durable_received_at_ms: AtomicU64::new(scan.last_received_at_ms),
            durable_generation: AtomicU64::new(scan.last_generation),
            durable_data_generation: AtomicU64::new(scan.last_data_generation),
            consumed_received_at_ms: AtomicU64::new(0),
            durable_offset: AtomicU64::new(scan.valid_bytes),
            next_generation: AtomicU64::new(next_generation),
            recovered_sequence: scan.last_sequence,
            recovered_active_epoch,
            recovered_active_resume_offset: scan.last_data_end_offset,
            recovered_last_data_generation: scan.last_data_generation,
            current_generation: AtomicU64::new(0),
            queue_bytes: AtomicU64::new(0),
            queue_high_water_bytes: AtomicU64::new(0),
            uncommitted_events: AtomicU64::new(0),
            oldest_uncommitted_epoch_ms: AtomicU64::new(0),
            last_commit_latency_us: AtomicU64::new(0),
            deadline_breaches: AtomicU64::new(0),
            deadline_degraded: AtomicBool::new(false),
            last_deadline_breach_age_us: AtomicU64::new(0),
            last_commit_oldest_age_us: AtomicU64::new(0),
            max_commit_oldest_age_us: AtomicU64::new(0),
            last_commit_batch_frames: AtomicU64::new(0),
            last_commit_batch_bytes: AtomicU64::new(0),
            last_commit_collect_us: AtomicU64::new(0),
            last_commit_collect_cpu_us: AtomicU64::new(u64::MAX),
            last_commit_rotate_us: AtomicU64::new(0),
            last_commit_rotate_cpu_us: AtomicU64::new(u64::MAX),
            last_commit_write_us: AtomicU64::new(0),
            last_commit_write_cpu_us: AtomicU64::new(u64::MAX),
            last_commit_sync_us: AtomicU64::new(0),
            last_commit_sync_cpu_us: AtomicU64::new(u64::MAX),
            last_commit_bookkeeping_us: AtomicU64::new(0),
            last_commit_bookkeeping_cpu_us: AtomicU64::new(u64::MAX),
            last_commit_thread_cpu_us: AtomicU64::new(u64::MAX),
            backpressure_failures: AtomicU64::new(0),
            write_errors: AtomicU64::new(0),
            sync_errors: AtomicU64::new(0),
            archive_errors: AtomicU64::new(0),
            shutdown_errors: AtomicU64::new(0),
            recovered_truncated_bytes: AtomicU64::new(scan.truncated_bytes),
            external_gaps: AtomicU64::new(0),
            recoveries: AtomicU64::new(0),
            duplicate_frames: AtomicU64::new(0),
            parse_rejections: AtomicU64::new(0),
            active_epoch: AtomicU64::new(recovered_active_epoch),
            compression_backlog: AtomicU64::new(0),
            archive_jobs: Mutex::new(Vec::new()),
            active_file_lock: Mutex::new(()),
            ingress_order: AsyncMutex::new(()),
            fatal_error: Mutex::new(None),
            closed: AtomicBool::new(false),
            reader_opened: AtomicBool::new(false),
            process_identity: identity.clone(),
            #[cfg(test)]
            fail_next_sync_for_test: AtomicBool::new(false),
            #[cfg(test)]
            shutdown_after_drain_check: Mutex::new(None),
        });
        if scan.truncated_bytes > 0 {
            warn!(
                event_code = "market.tape.tail_truncated",
                feed = feed.as_str(),
                symbol,
                truncated_bytes = scan.truncated_bytes,
                "recovered incomplete market tape tail"
            );
        }
        let writer_state = state.clone();
        let join = std::thread::Builder::new()
            .name(format!(
                "market-tape-{}-{}",
                feed.as_str(),
                symbol.to_ascii_lowercase()
            ))
            .spawn(move || writer_loop(writer_state, file, receiver))
            .context("failed to spawn market tape writer")?;
        *state.join.lock().unwrap() = Some(join);
        Ok(state)
    }

    fn check_healthy(&self) -> anyhow::Result<()> {
        if let Some(error) = self.fatal_error.lock().unwrap().clone() {
            anyhow::bail!(
                "market tape {} {} is failed: {error}",
                self.feed.as_str(),
                self.symbol
            );
        }
        ensure!(
            !self.closed.load(Ordering::Acquire),
            "market tape stream is closed"
        );
        Ok(())
    }

    async fn enqueue_data(
        self: &Arc<Self>,
        identity: MarketFrameIdentityV1,
        source: MarketFrameSourceV1,
        payload: RawMarketPayload,
    ) -> anyhow::Result<oneshot::Receiver<Result<(), String>>> {
        let queued_at = Instant::now();
        let payload_bytes = payload.bytes().len().max(1);
        let permits =
            u32::try_from(payload_bytes).context("market tape frame byte budget overflow")?;
        let permit = match tokio::time::timeout(
            self.settings.max_uncommitted_age,
            self.byte_budget.clone().acquire_many_owned(permits),
        )
        .await
        {
            Ok(result) => result.context("market tape byte budget closed")?,
            Err(_) => {
                self.fail(
                    MarketTapeFailureKind::Backpressure,
                    "market tape byte budget remained full beyond max_uncommitted_age",
                );
                anyhow::bail!("market tape byte budget wait exceeded max_uncommitted_age")
            }
        };
        let metadata =
            FrameMetadataV1::for_data(self, &identity, source, payload.kind(), payload.bytes());
        self.enqueue_command(WriterCommand::Append {
            metadata,
            payload,
            queued_at,
            queue_bytes: payload_bytes as u64,
            _permit: permit,
            _command_permit: None,
            completion: None,
        })
        .await
    }

    async fn commit_control(
        self: &Arc<Self>,
        kind: MarketRawRecordKindV1,
        generation: u64,
        reason: Option<String>,
    ) -> anyhow::Result<()> {
        self.check_healthy()?;
        let queued_at = Instant::now();
        let permit = match tokio::time::timeout(
            self.settings.max_uncommitted_age,
            self.byte_budget.clone().acquire_owned(),
        )
        .await
        {
            Ok(result) => result.context("market tape byte budget closed")?,
            Err(_) => {
                self.fail(
                    MarketTapeFailureKind::Backpressure,
                    "market tape control frame waited too long for byte budget",
                );
                anyhow::bail!("market tape control frame exceeded max_uncommitted_age")
            }
        };
        let metadata = FrameMetadataV1::for_control(self, kind, generation, reason);
        let wait = self
            .enqueue_command(WriterCommand::Append {
                metadata,
                payload: RawMarketPayload::None,
                queued_at,
                queue_bytes: 1,
                _permit: permit,
                _command_permit: None,
                completion: None,
            })
            .await?;
        match wait.await {
            Ok(Ok(())) => Ok(()),
            Ok(Err(error)) => anyhow::bail!(error),
            Err(_) => anyhow::bail!("market tape writer stopped before committing control record"),
        }
    }

    async fn enqueue_command(
        self: &Arc<Self>,
        mut command: WriterCommand,
    ) -> anyhow::Result<oneshot::Receiver<Result<(), String>>> {
        self.check_healthy()?;
        let command_permit = match tokio::time::timeout(
            self.settings.max_uncommitted_age,
            self.command_budget.clone().acquire_owned(),
        )
        .await
        {
            Ok(result) => result.context("market tape command budget closed")?,
            Err(_) => {
                let error = "market tape command queue remained full beyond max_uncommitted_age";
                self.fail(MarketTapeFailureKind::Backpressure, error);
                anyhow::bail!(error)
            }
        };
        self.check_healthy()?;
        command.set_command_permit(command_permit);
        let queue_bytes = command.queue_bytes();
        let queued = self.queue_bytes.fetch_add(queue_bytes, Ordering::AcqRel) + queue_bytes;
        self.queue_high_water_bytes
            .fetch_max(queued, Ordering::Relaxed);
        let pending = self.uncommitted_events.fetch_add(1, Ordering::AcqRel);
        if pending == 0 {
            self.oldest_uncommitted_epoch_ms
                .store(now_epoch_ms(), Ordering::Release);
        }
        let (completion, wait) = oneshot::channel();
        command.set_completion(completion);
        if self.sender.try_send(command).is_err() {
            self.queue_bytes.fetch_sub(queue_bytes, Ordering::AcqRel);
            if self.uncommitted_events.fetch_sub(1, Ordering::AcqRel) == 1 {
                self.oldest_uncommitted_epoch_ms.store(0, Ordering::Release);
            }
            let error = "market tape writer stopped before accepting frame";
            self.fail(MarketTapeFailureKind::Backpressure, error);
            anyhow::bail!(error);
        }
        Ok(wait)
    }

    fn snapshot(&self) -> MarketTapeStreamHealthSnapshot {
        let oldest = self.oldest_uncommitted_epoch_ms.load(Ordering::Acquire);
        let durable_sequence = self.durable_sequence.load(Ordering::Acquire);
        let consumed_sequence = self.consumed_sequence.load(Ordering::Acquire);
        let durable_received_at_ms = self.durable_received_at_ms.load(Ordering::Acquire);
        let consumed_received_at_ms = self.consumed_received_at_ms.load(Ordering::Acquire);
        MarketTapeStreamHealthSnapshot {
            feed: self.feed,
            symbol: self.symbol.clone(),
            received_sequence: self.received_sequence.load(Ordering::Acquire),
            durable_sequence,
            consumed_sequence,
            consumer_lag_frames: durable_sequence.saturating_sub(consumed_sequence),
            consumer_lag_ms: (durable_sequence > consumed_sequence
                && durable_received_at_ms > 0
                && consumed_received_at_ms > 0)
                .then(|| durable_received_at_ms.saturating_sub(consumed_received_at_ms)),
            writer_queue_bytes: self.queue_bytes.load(Ordering::Acquire),
            writer_queue_high_water_bytes: self.queue_high_water_bytes.load(Ordering::Acquire),
            uncommitted_events: self.uncommitted_events.load(Ordering::Acquire),
            oldest_uncommitted_age_ms: (oldest > 0).then(|| now_epoch_ms().saturating_sub(oldest)),
            last_commit_latency_us: self.last_commit_latency_us.load(Ordering::Acquire),
            deadline_breaches: self.deadline_breaches.load(Ordering::Acquire),
            deadline_degraded: self.deadline_degraded.load(Ordering::Acquire),
            last_deadline_breach_age_us: nonzero_metric(
                self.last_deadline_breach_age_us.load(Ordering::Acquire),
            ),
            last_commit_oldest_age_us: self.last_commit_oldest_age_us.load(Ordering::Acquire),
            max_commit_oldest_age_us: self.max_commit_oldest_age_us.load(Ordering::Acquire),
            last_commit_batch_frames: self.last_commit_batch_frames.load(Ordering::Acquire),
            last_commit_batch_bytes: self.last_commit_batch_bytes.load(Ordering::Acquire),
            last_commit_collect_us: self.last_commit_collect_us.load(Ordering::Acquire),
            last_commit_collect_cpu_us: optional_metric(
                self.last_commit_collect_cpu_us.load(Ordering::Acquire),
            ),
            last_commit_rotate_us: self.last_commit_rotate_us.load(Ordering::Acquire),
            last_commit_rotate_cpu_us: optional_metric(
                self.last_commit_rotate_cpu_us.load(Ordering::Acquire),
            ),
            last_commit_write_us: self.last_commit_write_us.load(Ordering::Acquire),
            last_commit_write_cpu_us: optional_metric(
                self.last_commit_write_cpu_us.load(Ordering::Acquire),
            ),
            last_commit_sync_us: self.last_commit_sync_us.load(Ordering::Acquire),
            last_commit_sync_cpu_us: optional_metric(
                self.last_commit_sync_cpu_us.load(Ordering::Acquire),
            ),
            last_commit_bookkeeping_us: self.last_commit_bookkeeping_us.load(Ordering::Acquire),
            last_commit_bookkeeping_cpu_us: optional_metric(
                self.last_commit_bookkeeping_cpu_us.load(Ordering::Acquire),
            ),
            last_commit_thread_cpu_us: optional_metric(
                self.last_commit_thread_cpu_us.load(Ordering::Acquire),
            ),
            backpressure_failures: self.backpressure_failures.load(Ordering::Acquire),
            write_errors: self.write_errors.load(Ordering::Acquire),
            sync_errors: self.sync_errors.load(Ordering::Acquire),
            archive_errors: self.archive_errors.load(Ordering::Acquire),
            shutdown_errors: self.shutdown_errors.load(Ordering::Acquire),
            recovered_truncated_bytes: self.recovered_truncated_bytes.load(Ordering::Acquire),
            external_gaps: self.external_gaps.load(Ordering::Acquire),
            recoveries: self.recoveries.load(Ordering::Acquire),
            duplicate_frames: self.duplicate_frames.load(Ordering::Acquire),
            parse_rejections: self.parse_rejections.load(Ordering::Acquire),
            active_segment_epoch: self.active_epoch.load(Ordering::Acquire),
            compression_backlog: self.compression_backlog.load(Ordering::Acquire),
            active_segment_bytes: fs::metadata(&self.active_path)
                .map(|metadata| metadata.len())
                .unwrap_or(0),
            fatal_error: self.fatal_error.lock().unwrap().clone(),
            active_path: self.active_path.clone(),
        }
    }

    fn fail(&self, kind: MarketTapeFailureKind, error: impl Into<String>) {
        let error = error.into();
        let mut fatal = self.fatal_error.lock().unwrap();
        let mut first_failure = false;
        if fatal.is_none() {
            error!(
                event_code = "market.tape.failed",
                feed = self.feed.as_str(),
                symbol = %self.symbol,
                error = %error,
                "market tape stream failed closed"
            );
            *fatal = Some(error.clone());
            first_failure = true;
        }
        drop(fatal);
        if first_failure {
            match kind {
                MarketTapeFailureKind::Backpressure => {
                    self.backpressure_failures.fetch_add(1, Ordering::Relaxed);
                }
                MarketTapeFailureKind::Write => {
                    self.write_errors.fetch_add(1, Ordering::Relaxed);
                }
                MarketTapeFailureKind::Sync => {
                    self.sync_errors.fetch_add(1, Ordering::Relaxed);
                }
                MarketTapeFailureKind::Archive => {
                    self.archive_errors.fetch_add(1, Ordering::Relaxed);
                }
                MarketTapeFailureKind::Shutdown => {
                    self.shutdown_errors.fetch_add(1, Ordering::Relaxed);
                }
            }
            let _ = self.sender.try_send(WriterCommand::Abort { reason: error });
        }
        self.notify.notify_waiters();
    }
}

impl FrameMetadataV1 {
    fn for_data(
        state: &StreamState,
        identity: &MarketFrameIdentityV1,
        source: MarketFrameSourceV1,
        payload_kind: RawPayloadKind,
        payload: &[u8],
    ) -> Self {
        Self {
            schema_version: MARKET_RAW_FRAME_SCHEMA_V1.to_string(),
            kind: MarketRawRecordKindV1::Data,
            feed: state.feed,
            symbol: state.symbol.clone(),
            ingress_sequence: Some(identity.ingress_sequence),
            connection_generation: identity.connection_generation,
            received_at: Some(identity.received_at),
            durable_at: Utc::now(),
            source: Some(source),
            payload_kind,
            payload_len: payload.len(),
            payload_sha256: sha256_hex(payload),
            reason: None,
            service: state.process_identity.service.clone(),
            session_id: state.process_identity.session_id.clone(),
            run_id: state.process_identity.run_id.clone(),
        }
    }

    fn for_control(
        state: &StreamState,
        kind: MarketRawRecordKindV1,
        generation: u64,
        reason: Option<String>,
    ) -> Self {
        Self {
            schema_version: MARKET_RAW_FRAME_SCHEMA_V1.to_string(),
            kind,
            feed: state.feed,
            symbol: state.symbol.clone(),
            ingress_sequence: None,
            connection_generation: generation,
            received_at: None,
            durable_at: Utc::now(),
            source: None,
            payload_kind: RawPayloadKind::None,
            payload_len: 0,
            payload_sha256: sha256_hex(&[]),
            reason,
            service: state.process_identity.service.clone(),
            session_id: state.process_identity.session_id.clone(),
            run_id: state.process_identity.run_id.clone(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum MarketTapeFailureKind {
    Backpressure,
    Write,
    Sync,
    Archive,
    Shutdown,
}

enum WriterCommand {
    Append {
        metadata: FrameMetadataV1,
        payload: RawMarketPayload,
        queued_at: Instant,
        queue_bytes: u64,
        _permit: tokio::sync::OwnedSemaphorePermit,
        _command_permit: Option<tokio::sync::OwnedSemaphorePermit>,
        completion: Option<oneshot::Sender<Result<(), String>>>,
    },
    Shutdown {
        completion: oneshot::Sender<Result<(), String>>,
    },
    Abort {
        reason: String,
    },
}

impl WriterCommand {
    fn queue_bytes(&self) -> u64 {
        match self {
            Self::Append { queue_bytes, .. } => *queue_bytes,
            Self::Shutdown { .. } | Self::Abort { .. } => 0,
        }
    }

    fn set_completion(&mut self, sender: oneshot::Sender<Result<(), String>>) {
        if let Self::Append { completion, .. } = self {
            *completion = Some(sender);
        }
    }

    fn set_command_permit(&mut self, permit: tokio::sync::OwnedSemaphorePermit) {
        if let Self::Append {
            _command_permit, ..
        } = self
        {
            *_command_permit = Some(permit);
        }
    }

    fn queued_at(&self) -> Option<Instant> {
        match self {
            Self::Append { queued_at, .. } => Some(*queued_at),
            Self::Shutdown { .. } | Self::Abort { .. } => None,
        }
    }
}

fn writer_loop(
    state: Arc<StreamState>,
    mut file: File,
    mut receiver: mpsc::Receiver<WriterCommand>,
) {
    let mut pending: Option<WriterCommand> = None;
    let mut segment_started = Instant::now();
    loop {
        let first = pending.take().or_else(|| receiver.blocking_recv());
        let Some(first) = first else { break };
        if let WriterCommand::Shutdown { completion } = first {
            let result = finish_writer(&state, &mut file).map_err(|error| {
                let message = format!("{error:#}");
                state.fail(MarketTapeFailureKind::Shutdown, message.clone());
                message
            });
            let _ = completion.send(result);
            break;
        }
        if let WriterCommand::Abort { reason } = first {
            while let Ok(command) = receiver.try_recv() {
                complete_command_failed(&state, command, &reason);
            }
            break;
        }

        let started = Instant::now();
        let cpu_timer = ThreadCpuTimer::start();
        let collect_cpu_timer = ThreadCpuTimer::start();
        let deadline = started + state.settings.commit_interval;
        let mut batch = vec![first];
        let mut batch_bytes = batch[0].queue_bytes() as usize;
        while batch.len() < state.settings.batch_max_frames
            && batch_bytes < state.settings.batch_max_bytes
        {
            match receiver.try_recv() {
                Ok(command @ WriterCommand::Append { .. }) => {
                    let bytes = command.queue_bytes() as usize;
                    if batch_bytes.saturating_add(bytes) > state.settings.batch_max_bytes {
                        pending = Some(command);
                        break;
                    }
                    batch_bytes += bytes;
                    batch.push(command);
                }
                Ok(command @ WriterCommand::Shutdown { .. }) => {
                    pending = Some(command);
                    break;
                }
                Ok(command @ WriterCommand::Abort { .. }) => {
                    pending = Some(command);
                    break;
                }
                Err(mpsc::error::TryRecvError::Empty) => {
                    if Instant::now() >= deadline {
                        break;
                    }
                    std::thread::sleep(Duration::from_micros(100));
                }
                Err(mpsc::error::TryRecvError::Disconnected) => break,
            }
        }
        let collect_us = elapsed_us(started);
        let collect_cpu_us = collect_cpu_timer.elapsed_us();

        let rotate_started = Instant::now();
        let rotate_cpu_timer = ThreadCpuTimer::start();
        let rotation_result: anyhow::Result<()> = (|| {
            if should_rotate(&state, &file, segment_started)? {
                rotate_active_segment(&state, &mut file)?;
                segment_started = Instant::now();
            }
            Ok(())
        })();
        let rotate_us = elapsed_us(rotate_started);
        let rotate_cpu_us = rotate_cpu_timer.elapsed_us();
        let commit_result = match rotation_result {
            Ok(()) => commit_batch(&state, &mut file, &batch),
            Err(error) => Err(BatchCommitFailure {
                kind: MarketTapeFailureKind::Write,
                error: error.context("failed to rotate market tape segment"),
            }),
        };
        match commit_result {
            Ok(commit) => {
                let bookkeeping_started = Instant::now();
                let bookkeeping_cpu_timer = ThreadCpuTimer::start();
                state
                    .durable_offset
                    .store(commit.durable_offset, Ordering::Release);
                state
                    .durable_sequence
                    .fetch_max(commit.durable_sequence, Ordering::Release);
                if let Some(generation) = batch
                    .iter()
                    .filter_map(|command| match command {
                        WriterCommand::Append { metadata, .. } => {
                            Some(metadata.connection_generation)
                        }
                        WriterCommand::Shutdown { .. } | WriterCommand::Abort { .. } => None,
                    })
                    .max()
                {
                    state
                        .durable_generation
                        .fetch_max(generation, Ordering::Release);
                }
                if let Some(generation) = batch
                    .iter()
                    .filter_map(|command| match command {
                        WriterCommand::Append { metadata, .. }
                            if metadata.kind == MarketRawRecordKindV1::Data =>
                        {
                            Some(metadata.connection_generation)
                        }
                        WriterCommand::Append { .. }
                        | WriterCommand::Shutdown { .. }
                        | WriterCommand::Abort { .. } => None,
                    })
                    .max()
                {
                    state
                        .durable_data_generation
                        .fetch_max(generation, Ordering::Release);
                }
                if let Some(received_at_ms) = batch
                    .iter()
                    .filter_map(|command| match command {
                        WriterCommand::Append { metadata, .. } => metadata
                            .received_at
                            .map(|value| u64::try_from(value.timestamp_millis()).unwrap_or(0)),
                        WriterCommand::Shutdown { .. } | WriterCommand::Abort { .. } => None,
                    })
                    .max()
                {
                    state
                        .durable_received_at_ms
                        .fetch_max(received_at_ms, Ordering::Release);
                }
                if commit.deadline_breached {
                    state.deadline_breaches.fetch_add(1, Ordering::Relaxed);
                    state
                        .last_deadline_breach_age_us
                        .store(commit.oldest_age_us, Ordering::Release);
                    if !state.deadline_degraded.swap(true, Ordering::AcqRel) {
                        warn!(
                            event_code = "market.tape.deadline_breached",
                            feed = state.feed.as_str(),
                            symbol = %state.symbol,
                            oldest_age_us = commit.oldest_age_us,
                            objective_us = duration_us(state.settings.max_uncommitted_age),
                            "market tape commit latency objective breached; continuing ordered durability catch-up"
                        );
                    }
                } else if state.deadline_degraded.swap(false, Ordering::AcqRel) {
                    info!(
                        event_code = "market.tape.deadline_recovered",
                        feed = state.feed.as_str(),
                        symbol = %state.symbol,
                        oldest_age_us = commit.oldest_age_us,
                        objective_us = duration_us(state.settings.max_uncommitted_age),
                        "market tape commit latency recovered"
                    );
                }
                let batch_frames = u64::try_from(batch.len()).unwrap_or(u64::MAX);
                let batch_bytes = u64::try_from(batch_bytes).unwrap_or(u64::MAX);
                complete_batch(&state, batch, Ok(()));
                state.notify.notify_waiters();
                let bookkeeping_us = elapsed_us(bookkeeping_started);
                let bookkeeping_cpu_us = bookkeeping_cpu_timer.elapsed_us();
                let wall_us = elapsed_us(started);
                let thread_cpu_us = cpu_timer.elapsed_us();
                state
                    .last_commit_latency_us
                    .store(wall_us, Ordering::Release);
                state
                    .last_commit_oldest_age_us
                    .store(commit.oldest_age_us, Ordering::Release);
                state
                    .max_commit_oldest_age_us
                    .fetch_max(commit.oldest_age_us, Ordering::Relaxed);
                state
                    .last_commit_batch_frames
                    .store(batch_frames, Ordering::Release);
                state
                    .last_commit_batch_bytes
                    .store(batch_bytes, Ordering::Release);
                state
                    .last_commit_collect_us
                    .store(collect_us, Ordering::Release);
                state
                    .last_commit_collect_cpu_us
                    .store(collect_cpu_us.unwrap_or(u64::MAX), Ordering::Release);
                state
                    .last_commit_rotate_us
                    .store(rotate_us, Ordering::Release);
                state
                    .last_commit_rotate_cpu_us
                    .store(rotate_cpu_us.unwrap_or(u64::MAX), Ordering::Release);
                state
                    .last_commit_write_us
                    .store(commit.write_us, Ordering::Release);
                state
                    .last_commit_write_cpu_us
                    .store(commit.write_cpu_us.unwrap_or(u64::MAX), Ordering::Release);
                state
                    .last_commit_sync_us
                    .store(commit.sync_us, Ordering::Release);
                state
                    .last_commit_sync_cpu_us
                    .store(commit.sync_cpu_us.unwrap_or(u64::MAX), Ordering::Release);
                state
                    .last_commit_bookkeeping_us
                    .store(bookkeeping_us, Ordering::Release);
                state
                    .last_commit_bookkeeping_cpu_us
                    .store(bookkeeping_cpu_us.unwrap_or(u64::MAX), Ordering::Release);
                state
                    .last_commit_thread_cpu_us
                    .store(thread_cpu_us.unwrap_or(u64::MAX), Ordering::Release);
                if wall_us > 20_000 {
                    debug!(
                        event_code = "market.tape.commit_slow",
                        feed = state.feed.as_str(),
                        symbol = %state.symbol,
                        batch_frames,
                        batch_bytes,
                        collect_us,
                        collect_cpu_us = ?collect_cpu_us,
                        rotate_us,
                        rotate_cpu_us = ?rotate_cpu_us,
                        write_us = commit.write_us,
                        write_cpu_us = ?commit.write_cpu_us,
                        sync_us = commit.sync_us,
                        sync_cpu_us = ?commit.sync_cpu_us,
                        bookkeeping_us,
                        bookkeeping_cpu_us = ?bookkeeping_cpu_us,
                        wall_us,
                        thread_cpu_us = ?thread_cpu_us,
                        oldest_age_us = commit.oldest_age_us,
                        deadline_breached = commit.deadline_breached,
                        "market tape commit exceeded target"
                    );
                }
            }
            Err(failure) => {
                let message = format!("{:#}", failure.error);
                state.fail(failure.kind, message.clone());
                complete_batch(&state, batch, Err(message.clone()));
                while let Ok(command) = receiver.try_recv() {
                    complete_command_failed(&state, command, &message);
                }
                break;
            }
        }
    }
    state.closed.store(true, Ordering::Release);
    state.notify.notify_waiters();
}

fn should_rotate(
    state: &StreamState,
    file: &File,
    segment_started: Instant,
) -> anyhow::Result<bool> {
    let threshold_reached = file.metadata()?.len() >= state.settings.segment_max_bytes
        || segment_started.elapsed() >= state.settings.segment_max_age;
    Ok(threshold_reached
        && state.consumed_sequence.load(Ordering::Acquire)
            == state.durable_sequence.load(Ordering::Acquire))
}

fn rotate_active_segment(state: &Arc<StreamState>, file: &mut File) -> anyhow::Result<()> {
    file.sync_data()?;
    let active_file_guard = state.active_file_lock.lock().unwrap();
    let closed_dir = state.active_path.parent().unwrap().join("closed");
    fs::create_dir_all(&closed_dir)?;
    let epoch = state.active_epoch.load(Ordering::Acquire);
    let sequence = state.durable_sequence.load(Ordering::Acquire);
    let last_generation = state.durable_generation.load(Ordering::Acquire);
    let last_data_generation = state.durable_data_generation.load(Ordering::Acquire);
    let last_received_at_ms = state.durable_received_at_ms.load(Ordering::Acquire);
    let stem = format!(
        "segment-{epoch:06}-{}-{sequence:020}",
        Utc::now().format("%Y%m%dT%H%M%S%.3fZ")
    );
    let raw_path = closed_dir.join(format!("{stem}.market-tape-v1"));
    fs::rename(&state.active_path, &raw_path).with_context(|| {
        format!(
            "failed to close market tape segment {}",
            state.active_path.display()
        )
    })?;
    *file = OpenOptions::new()
        .create_new(true)
        .read(true)
        .write(true)
        .open(&state.active_path)?;
    if let Some(parent) = state.active_path.parent() {
        File::open(parent)?.sync_data()?;
    }
    state.durable_offset.store(0, Ordering::Release);
    state.active_epoch.fetch_add(1, Ordering::AcqRel);
    state.notify.notify_waiters();
    drop(active_file_guard);

    state.compression_backlog.fetch_add(1, Ordering::AcqRel);
    debug!(
        event_code = "market.tape.segment_closed",
        feed = state.feed.as_str(),
        symbol = %state.symbol,
        epoch,
        sequence,
        path = %raw_path.display(),
        "market tape segment queued for archive"
    );
    let archive_state = state.clone();
    let job = std::thread::Builder::new()
        .name(format!(
            "market-tape-archive-{}-{epoch}",
            state.feed.as_str()
        ))
        .spawn(move || {
            let result = archive_closed_segment(
                &archive_state,
                &raw_path,
                &stem,
                ClosedSegmentTail {
                    last_sequence: sequence,
                    last_generation,
                    last_data_generation,
                    last_received_at_ms,
                    segment_epoch: epoch,
                },
            );
            archive_state
                .compression_backlog
                .fetch_sub(1, Ordering::AcqRel);
            if let Err(error) = &result {
                archive_state.fail(
                    MarketTapeFailureKind::Archive,
                    format!("market tape archive failed: {error:#}"),
                );
            }
            result
        })?;
    state.archive_jobs.lock().unwrap().push(job);
    Ok(())
}

#[derive(Debug, Serialize, Deserialize)]
struct MarketTapeSegmentManifestV1 {
    schema_version: String,
    feed: MarketFeedKind,
    symbol: String,
    raw_bytes: u64,
    raw_sha256: String,
    gzip_bytes: u64,
    gzip_sha256: String,
    closed_at: DateTime<Utc>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    last_sequence: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    last_generation: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    last_data_generation: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    last_received_at_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    segment_epoch: Option<u64>,
}

#[derive(Debug, Clone, Copy)]
struct ClosedSegmentTail {
    last_sequence: u64,
    last_generation: u64,
    last_data_generation: u64,
    last_received_at_ms: u64,
    segment_epoch: u64,
}

fn archive_closed_segment(
    state: &StreamState,
    raw_path: &Path,
    stem: &str,
    tail: ClosedSegmentTail,
) -> anyhow::Result<()> {
    let mut verification = OpenOptions::new().read(true).write(true).open(raw_path)?;
    let raw_len = verification.metadata()?.len();
    let scan = scan_and_recover(
        &mut verification,
        state.feed,
        &state.symbol,
        state.settings.max_frame_bytes,
        0,
        0,
        0,
        0,
    )?;
    ensure!(
        scan.truncated_bytes == 0 && scan.valid_bytes == raw_len,
        "closed market tape segment has an incomplete tail"
    );
    drop(verification);

    let raw_sha256 = sha256_file(raw_path)?;
    let gzip_path = raw_path.with_file_name(format!("{stem}.market-tape-v1.gz"));
    let gzip_temp = gzip_path.with_extension("gz.tmp");
    {
        let input = File::open(raw_path)?;
        let output = OpenOptions::new()
            .create_new(true)
            .write(true)
            .open(&gzip_temp)?;
        let mut encoder = GzEncoder::new(output, Compression::default());
        std::io::copy(&mut BufReader::new(input), &mut encoder)?;
        let output = encoder.finish()?;
        output.sync_data()?;
    }
    let gzip_sha256 = sha256_file(&gzip_temp)?;
    let gzip_bytes = fs::metadata(&gzip_temp)?.len();
    verify_gzip_matches(&gzip_temp, &raw_sha256)?;

    let segment_name = parse_closed_segment_name(raw_path)?;
    ensure!(
        scan.last_sequence == 0 || scan.last_sequence == segment_name.durable_sequence,
        "closed market tape filename sequence does not match durable content"
    );
    ensure!(
        tail.last_sequence == segment_name.durable_sequence,
        "closed market tape tail sequence does not match filename"
    );
    ensure!(
        tail.segment_epoch == segment_name.epoch,
        "closed market tape tail epoch does not match filename"
    );

    let manifest_path = raw_path.with_file_name(format!("{stem}.manifest.json"));
    let manifest_temp = manifest_path.with_extension("json.tmp");
    let manifest = MarketTapeSegmentManifestV1 {
        schema_version: "market_tape_segment_manifest.v1".to_string(),
        feed: state.feed,
        symbol: state.symbol.clone(),
        raw_bytes: raw_len,
        raw_sha256,
        gzip_bytes,
        gzip_sha256,
        closed_at: Utc::now(),
        last_sequence: Some(tail.last_sequence),
        last_generation: Some(tail.last_generation.max(scan.last_generation)),
        last_data_generation: Some(tail.last_data_generation.max(scan.last_data_generation)),
        last_received_at_ms: Some(tail.last_received_at_ms),
        segment_epoch: Some(tail.segment_epoch),
    };
    {
        let mut output = OpenOptions::new()
            .create_new(true)
            .write(true)
            .open(&manifest_temp)?;
        serde_json::to_writer_pretty(&mut output, &manifest)?;
        output.write_all(b"\n")?;
        output.sync_data()?;
    }
    {
        // Compression can run concurrently, but publication/removal and the
        // budget scan must see one stable directory namespace.
        let _maintenance = ARCHIVE_MAINTENANCE_LOCK
            .get_or_init(|| Mutex::new(()))
            .lock()
            .unwrap();
        fs::rename(&gzip_temp, &gzip_path)?;
        fs::rename(&manifest_temp, &manifest_path)?;
        File::open(raw_path.parent().unwrap())?.sync_data()?;
        fs::remove_file(raw_path)?;
        cleanup_expired_verified_segments_locked(
            &state.settings.root,
            state.settings.retention_days,
        )?;
        enforce_budget_without_deleting_unexpired(state)?;
    }
    Ok(())
}

fn sha256_file(path: &Path) -> anyhow::Result<String> {
    let mut file = File::open(path)?;
    let mut digest = Sha256::new();
    let mut buffer = [0_u8; 64 * 1024];
    loop {
        let read = file.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        digest.update(&buffer[..read]);
    }
    Ok(digest
        .finalize()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect())
}

fn verify_gzip_matches(gzip_path: &Path, expected_raw_sha256: &str) -> anyhow::Result<()> {
    let mut decoder = GzDecoder::new(File::open(gzip_path)?);
    let mut digest = Sha256::new();
    let mut buffer = [0_u8; 64 * 1024];
    loop {
        let read = decoder.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        digest.update(&buffer[..read]);
    }
    let actual = digest
        .finalize()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect::<String>();
    ensure!(
        actual == expected_raw_sha256,
        "market tape gzip verification failed"
    );
    Ok(())
}

fn enforce_budget_without_deleting_unexpired(state: &StreamState) -> anyhow::Result<()> {
    let used = directory_size(&state.settings.root)?;
    ensure!(
        used <= state.settings.budget_bytes,
        "market tape budget exhausted at {used} bytes; unexpired segments are protected"
    );
    let available = available_space_bytes(&state.settings.root)?;
    ensure!(
        available >= state.settings.minimum_free_disk_bytes,
        "market tape free disk fell below protected minimum"
    );
    Ok(())
}

struct BatchCommitOutcome {
    durable_offset: u64,
    durable_sequence: u64,
    write_us: u64,
    write_cpu_us: Option<u64>,
    sync_us: u64,
    sync_cpu_us: Option<u64>,
    oldest_age_us: u64,
    deadline_breached: bool,
}

struct BatchCommitFailure {
    kind: MarketTapeFailureKind,
    error: anyhow::Error,
}

fn commit_batch(
    state: &StreamState,
    file: &mut File,
    batch: &[WriterCommand],
) -> Result<BatchCommitOutcome, BatchCommitFailure> {
    let batch_start_offset = file.stream_position().map_err(|error| BatchCommitFailure {
        kind: MarketTapeFailureKind::Write,
        error: anyhow::Error::new(error).context("failed to read market tape batch start offset"),
    })?;
    let mut durable_sequence = state.durable_sequence.load(Ordering::Acquire);
    let write_started = Instant::now();
    let write_cpu_timer = ThreadCpuTimer::start();
    let write_result = (|| -> anyhow::Result<()> {
        for command in batch {
            let WriterCommand::Append {
                metadata, payload, ..
            } = command
            else {
                continue;
            };
            write_frame(file, metadata, payload.bytes())?;
            if let Some(sequence) = metadata.ingress_sequence {
                durable_sequence = durable_sequence.max(sequence);
            }
        }
        Ok(())
    })();
    let write_us = elapsed_us(write_started);
    let write_cpu_us = write_cpu_timer.elapsed_us();
    if let Err(error) = write_result {
        return Err(BatchCommitFailure {
            kind: MarketTapeFailureKind::Write,
            error: rollback_failed_batch(file, batch_start_offset, error),
        });
    }
    let durable_offset = file.stream_position().map_err(|error| BatchCommitFailure {
        kind: MarketTapeFailureKind::Write,
        error: rollback_failed_batch(
            file,
            batch_start_offset,
            anyhow::Error::new(error).context("failed to read market tape batch end offset"),
        ),
    })?;
    let sync_started = Instant::now();
    let sync_cpu_timer = ThreadCpuTimer::start();
    #[cfg(test)]
    let sync_result = if state.fail_next_sync_for_test.swap(false, Ordering::AcqRel) {
        Err(anyhow::anyhow!("injected sync failure"))
    } else {
        file.sync_data().context("failed to sync market tape batch")
    };
    #[cfg(not(test))]
    let sync_result = file.sync_data().context("failed to sync market tape batch");
    let sync_us = elapsed_us(sync_started);
    let sync_cpu_us = sync_cpu_timer.elapsed_us();
    if let Err(error) = sync_result {
        return Err(BatchCommitFailure {
            kind: MarketTapeFailureKind::Sync,
            error: rollback_failed_batch(file, batch_start_offset, error),
        });
    }
    let oldest_age_us = batch
        .iter()
        .filter_map(WriterCommand::queued_at)
        .map(elapsed_us)
        .max()
        .unwrap_or(0);
    Ok(BatchCommitOutcome {
        durable_offset,
        durable_sequence,
        write_us,
        write_cpu_us,
        sync_us,
        sync_cpu_us,
        oldest_age_us,
        deadline_breached: oldest_age_us > duration_us(state.settings.max_uncommitted_age),
    })
}

fn rollback_failed_batch(
    file: &mut File,
    durable_offset: u64,
    primary: anyhow::Error,
) -> anyhow::Error {
    let rollback = (|| -> anyhow::Result<()> {
        file.set_len(durable_offset)
            .context("failed to truncate rejected market tape batch")?;
        file.seek(SeekFrom::Start(durable_offset))
            .context("failed to restore market tape cursor after rejected batch")?;
        file.sync_data()
            .context("failed to persist rejected market tape rollback")?;
        Ok(())
    })();
    match rollback {
        Ok(()) => primary.context(format!(
            "market tape batch rejected and rolled back to durable offset {durable_offset}"
        )),
        Err(rollback_error) => anyhow::anyhow!(
            "market tape batch failed ({primary:#}); rollback to durable offset {durable_offset} also failed ({rollback_error:#})"
        ),
    }
}

fn elapsed_us(started: Instant) -> u64 {
    started.elapsed().as_micros().min(u128::from(u64::MAX)) as u64
}

fn duration_us(duration: Duration) -> u64 {
    duration.as_micros().min(u128::from(u64::MAX)) as u64
}

fn optional_metric(value: u64) -> Option<u64> {
    (value != u64::MAX).then_some(value)
}

fn nonzero_metric(value: u64) -> Option<u64> {
    (value > 0).then_some(value)
}

fn finish_writer(state: &StreamState, file: &mut File) -> anyhow::Result<()> {
    let durable_offset = state.durable_offset.load(Ordering::Acquire);
    let generation = state.current_generation.swap(0, Ordering::SeqCst);
    let finish_result = (|| -> anyhow::Result<()> {
        if generation > 0 {
            let metadata = FrameMetadataV1::for_control(
                state,
                MarketRawRecordKindV1::GenerationEnded,
                generation,
                Some("writer shutdown".to_string()),
            );
            write_frame(file, &metadata, &[])?;
        }
        #[cfg(test)]
        if state.fail_next_sync_for_test.swap(false, Ordering::AcqRel) {
            anyhow::bail!("injected sync failure");
        }
        file.sync_data()
            .context("failed to sync final market tape batch")?;
        Ok(())
    })();
    if let Err(error) = finish_result {
        return Err(rollback_failed_batch(file, durable_offset, error));
    }
    state
        .durable_offset
        .store(file.stream_position()?, Ordering::Release);
    state.notify.notify_waiters();
    Ok(())
}

fn complete_batch(state: &StreamState, batch: Vec<WriterCommand>, result: Result<(), String>) {
    for command in batch {
        let WriterCommand::Append {
            metadata,
            queue_bytes,
            completion,
            ..
        } = command
        else {
            continue;
        };
        state.queue_bytes.fetch_sub(queue_bytes, Ordering::AcqRel);
        if result.is_ok() {
            match metadata.kind {
                MarketRawRecordKindV1::ExternalGap => {
                    state.external_gaps.fetch_add(1, Ordering::Relaxed);
                }
                MarketRawRecordKindV1::Recovery => {
                    state.recoveries.fetch_add(1, Ordering::Relaxed);
                }
                _ => {}
            }
        }
        if state.uncommitted_events.fetch_sub(1, Ordering::AcqRel) == 1 {
            state
                .oldest_uncommitted_epoch_ms
                .store(0, Ordering::Release);
        }
        if let Some(completion) = completion {
            let _ = completion.send(result.clone());
        }
    }
}

fn complete_command_failed(state: &StreamState, command: WriterCommand, error: &str) {
    match command {
        WriterCommand::Append {
            queue_bytes,
            completion,
            ..
        } => {
            state.queue_bytes.fetch_sub(queue_bytes, Ordering::AcqRel);
            if state.uncommitted_events.fetch_sub(1, Ordering::AcqRel) == 1 {
                state
                    .oldest_uncommitted_epoch_ms
                    .store(0, Ordering::Release);
            }
            if let Some(completion) = completion {
                let _ = completion.send(Err(error.to_string()));
            }
            state.notify.notify_waiters();
        }
        WriterCommand::Shutdown { completion } => {
            let _ = completion.send(Err(error.to_string()));
        }
        WriterCommand::Abort { .. } => {}
    }
}

impl MarketTapeGuard {
    pub async fn shutdown(mut self) -> anyhow::Result<()> {
        self.shutdown = true;
        let deadline = tokio::time::Instant::now() + Duration::from_secs(30);
        let streams = self
            .inner
            .streams
            .lock()
            .unwrap()
            .values()
            .cloned()
            .collect::<Vec<_>>();
        let mut failures = streams
            .iter()
            .filter_map(|stream| {
                stream
                    .fatal_error
                    .lock()
                    .unwrap()
                    .clone()
                    .map(|error| format!("{} {}: {error}", stream.feed.as_str(), stream.symbol))
            })
            .collect::<Vec<_>>();
        for stream in &streams {
            let fatal_reason = { stream.fatal_error.lock().unwrap().clone() };
            if let Some(reason) = fatal_reason {
                let _ = stream.sender.try_send(WriterCommand::Abort { reason });
                loop {
                    let notified = stream.notify.notified();
                    if stream.closed.load(Ordering::Acquire) {
                        break;
                    }
                    if tokio::time::timeout_at(deadline, notified).await.is_err() {
                        failures.push(format!(
                            "{} {}: stage=failed_writer_wait shutdown deadline exceeded",
                            stream.feed.as_str(),
                            stream.symbol
                        ));
                        break;
                    }
                }
                continue;
            }
            if stream.closed.load(Ordering::Acquire) {
                continue;
            }
            let mut failed_while_draining = false;
            loop {
                // notify_waiters does not retain a permit for a future waiter.
                // Subscribe BEFORE reading any state that can satisfy this wait.
                let notified = stream.notify.notified();
                let fatal_reason = { stream.fatal_error.lock().unwrap().clone() };
                if let Some(reason) = fatal_reason {
                    failures.push(format!(
                        "{} {}: {reason}",
                        stream.feed.as_str(),
                        stream.symbol
                    ));
                    let _ = stream.sender.try_send(WriterCommand::Abort { reason });
                    failed_while_draining = true;
                    break;
                }
                let received = stream.received_sequence.load(Ordering::Acquire);
                let durable = stream.durable_sequence.load(Ordering::Acquire);
                let consumed = stream.consumed_sequence.load(Ordering::Acquire);
                let reader_caught_up =
                    !stream.reader_opened.load(Ordering::Acquire) || consumed == durable;
                if received == durable && reader_caught_up {
                    break;
                }
                #[cfg(test)]
                if let Some(hook) = stream.shutdown_after_drain_check.lock().unwrap().take() {
                    hook();
                }
                if tokio::time::timeout_at(deadline, notified).await.is_err() {
                    failures.push(format!(
                        "{} {}: stage=drain shutdown timed out (received={}, durable={}, consumed={})",
                        stream.feed.as_str(),
                        stream.symbol,
                        stream.received_sequence.load(Ordering::Acquire),
                        stream.durable_sequence.load(Ordering::Acquire),
                        stream.consumed_sequence.load(Ordering::Acquire)
                    ));
                    break;
                }
            }
            if failed_while_draining {
                loop {
                    let notified = stream.notify.notified();
                    if stream.closed.load(Ordering::Acquire) {
                        break;
                    }
                    if tokio::time::timeout_at(deadline, notified).await.is_err() {
                        failures.push(format!(
                            "{} {}: stage=failed_writer_wait shutdown deadline exceeded",
                            stream.feed.as_str(),
                            stream.symbol
                        ));
                        break;
                    }
                }
                continue;
            }
            let (completion, wait) = oneshot::channel();
            match stream
                .sender
                .try_send(WriterCommand::Shutdown { completion })
            {
                Ok(()) => {}
                Err(_) => {
                    failures.push("market tape writer stopped during shutdown".to_string());
                    continue;
                }
            }
            match tokio::time::timeout_at(deadline, wait).await {
                Ok(Ok(Ok(()))) => {}
                Ok(Ok(Err(error))) => failures.push(format!(
                    "{} {}: stage=writer_ack {error}",
                    stream.feed.as_str(),
                    stream.symbol
                )),
                Ok(Err(_)) => failures.push(format!(
                    "{} {}: stage=writer_ack acknowledgement dropped",
                    stream.feed.as_str(),
                    stream.symbol
                )),
                Err(_) => failures.push(format!(
                    "{} {}: stage=writer_ack shutdown deadline exceeded",
                    stream.feed.as_str(),
                    stream.symbol
                )),
            }
        }
        for stream in streams {
            let join = stream.join.lock().unwrap().take();
            if let Some(join) = join {
                match tokio::time::timeout_at(
                    deadline,
                    tokio::task::spawn_blocking(move || join.join()),
                )
                .await
                {
                    Ok(Ok(Ok(()))) => {}
                    result => failures.push(format!(
                        "{} {}: stage=writer_join {result:?}",
                        stream.feed.as_str(),
                        stream.symbol
                    )),
                }
            }
            let archive_jobs = std::mem::take(&mut *stream.archive_jobs.lock().unwrap());
            for archive_job in archive_jobs {
                match tokio::time::timeout_at(
                    deadline,
                    tokio::task::spawn_blocking(move || archive_job.join()),
                )
                .await
                {
                    Ok(Ok(Ok(Ok(())))) => {}
                    result => failures.push(format!(
                        "{} {}: stage=archive_join {result:?}",
                        stream.feed.as_str(),
                        stream.symbol
                    )),
                }
            }
        }
        ensure!(
            failures.is_empty(),
            "market tape shutdown failed: {}",
            failures.join("; ")
        );
        Ok(())
    }
}

impl Drop for MarketTapeGuard {
    fn drop(&mut self) {
        if self.shutdown {
            return;
        }
        let streams = self.inner.streams.lock().unwrap();
        for stream in streams.values() {
            stream.fail(
                MarketTapeFailureKind::Shutdown,
                "market tape guard dropped without shutdown",
            );
        }
    }
}

struct ScanResult {
    valid_bytes: u64,
    truncated_bytes: u64,
    last_sequence: u64,
    last_generation: u64,
    last_data_generation: u64,
    last_data_end_offset: u64,
    last_received_at_ms: u64,
    max_segment_epoch: u64,
}

#[derive(Debug, PartialEq, Eq)]
struct ClosedSegmentName {
    epoch: u64,
    closed_at_key: String,
    durable_sequence: u64,
}

fn parse_closed_segment_name(path: &Path) -> anyhow::Result<ClosedSegmentName> {
    let name = path
        .file_name()
        .and_then(|name| name.to_str())
        .with_context(|| format!("invalid market tape segment path {}", path.display()))?;
    let stem = name
        .strip_suffix(".market-tape-v1.gz")
        .or_else(|| name.strip_suffix(".market-tape-v1"))
        .with_context(|| format!("invalid market tape segment name {name}"))?;
    let body = stem
        .strip_prefix("segment-")
        .with_context(|| format!("invalid market tape segment name {name}"))?;
    let (epoch, timestamp_and_sequence) = body
        .split_once('-')
        .with_context(|| format!("invalid market tape segment name {name}"))?;
    let (closed_at_key, durable_sequence) = timestamp_and_sequence
        .rsplit_once('-')
        .with_context(|| format!("invalid market tape segment name {name}"))?;
    ensure!(
        !closed_at_key.is_empty(),
        "invalid market tape segment name {name}"
    );
    Ok(ClosedSegmentName {
        epoch: epoch
            .parse()
            .with_context(|| format!("invalid market tape segment epoch in {name}"))?,
        closed_at_key: closed_at_key.to_string(),
        durable_sequence: durable_sequence
            .parse()
            .with_context(|| format!("invalid market tape segment sequence in {name}"))?,
    })
}

fn closed_segment_paths(stream_directory: &Path) -> anyhow::Result<Vec<PathBuf>> {
    let closed = stream_directory.join("closed");
    if !closed.exists() {
        return Ok(Vec::new());
    }
    let mut paths = fs::read_dir(&closed)?
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|path| {
            let name = path
                .file_name()
                .and_then(|name| name.to_str())
                .unwrap_or_default();
            name.ends_with(".market-tape-v1") || name.ends_with(".market-tape-v1.gz")
        })
        .collect::<Vec<_>>();
    // A crash can leave the verified gzip and its source raw file together.
    // Prefer the published gzip, but never hide a raw-only pending segment.
    let gzip_names = paths
        .iter()
        .filter_map(|path| {
            let name = path.file_name()?.to_str()?;
            name.strip_suffix(".gz").map(str::to_string)
        })
        .collect::<HashSet<_>>();
    paths.retain(|path| {
        let name = path
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or_default();
        name.ends_with(".gz") || !gzip_names.contains(name)
    });
    let mut keyed = paths
        .into_iter()
        .map(|path| parse_closed_segment_name(&path).map(|name| (name, path)))
        .collect::<anyhow::Result<Vec<_>>>()?;
    // Epochs from older builds restarted at one. The durable sequence encoded
    // at close is therefore the primary chronology; the timestamp orders
    // control-only segments that legitimately share the same sequence.
    keyed.sort_by(|(left, left_path), (right, right_path)| {
        left.durable_sequence
            .cmp(&right.durable_sequence)
            .then_with(|| left.closed_at_key.cmp(&right.closed_at_key))
            .then_with(|| left.epoch.cmp(&right.epoch))
            .then_with(|| left_path.cmp(right_path))
    });
    Ok(keyed.into_iter().map(|(_, path)| path).collect())
}

fn closed_segments_after_checkpoint(
    stream_directory: &Path,
    expected_feed: MarketFeedKind,
    expected_symbol: &str,
    max_frame_bytes: usize,
    checkpoint_sequence: u64,
) -> anyhow::Result<(VecDeque<PathBuf>, Option<u64>)> {
    let paths = closed_segment_paths(stream_directory)?;
    let mut first_unconsumed = paths.len();
    for (index, path) in paths.iter().enumerate() {
        if parse_closed_segment_name(path)?.durable_sequence > checkpoint_sequence {
            first_unconsumed = index;
            break;
        }
    }
    let mut last_delivered_generation = None;
    for path in paths[..first_unconsumed].iter().rev() {
        let is_gzip = path
            .file_name()
            .and_then(|name| name.to_str())
            .is_some_and(|name| name.ends_with(".gz"));
        if is_gzip {
            let manifest = read_manifest_for_segment(path)?;
            match manifest.last_data_generation {
                Some(generation) if generation > 0 => {
                    last_delivered_generation = Some(generation);
                    break;
                }
                Some(_) => continue,
                None => {
                    last_delivered_generation = Some(0);
                    break;
                }
            }
        } else {
            let scan = scan_closed_segment(path, expected_feed, expected_symbol, max_frame_bytes)?;
            if scan.last_data_generation > 0 {
                last_delivered_generation = Some(scan.last_data_generation);
                break;
            }
        }
    }
    if last_delivered_generation.is_none() && checkpoint_sequence > 0 {
        last_delivered_generation = Some(0);
    }
    Ok((
        paths.into_iter().skip(first_unconsumed).collect(),
        last_delivered_generation,
    ))
}

fn load_closed_segment(path: &Path) -> anyhow::Result<Vec<u8>> {
    let name = path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or_default();
    if !name.ends_with(".gz") {
        return fs::read(path)
            .with_context(|| format!("failed to read closed market tape {}", path.display()));
    }

    let stem = name
        .strip_suffix(".market-tape-v1.gz")
        .context("invalid market tape gzip name")?;
    let manifest = read_segment_manifest(path, stem)?;
    ensure!(
        sha256_file(path)? == manifest.gzip_sha256,
        "market tape gzip checksum mismatch"
    );
    let mut decoded = Vec::with_capacity(manifest.raw_bytes as usize);
    GzDecoder::new(File::open(path)?).read_to_end(&mut decoded)?;
    ensure!(
        decoded.len() as u64 == manifest.raw_bytes,
        "market tape gzip raw length mismatch"
    );
    ensure!(
        sha256_hex(&decoded) == manifest.raw_sha256,
        "market tape gzip raw checksum mismatch"
    );
    Ok(decoded)
}

fn read_segment_manifest(
    gzip_path: &Path,
    stem: &str,
) -> anyhow::Result<MarketTapeSegmentManifestV1> {
    let manifest_path = gzip_path.with_file_name(format!("{stem}.manifest.json"));
    let manifest: MarketTapeSegmentManifestV1 =
        serde_json::from_slice(&fs::read(&manifest_path).with_context(|| {
            format!("missing market tape manifest {}", manifest_path.display())
        })?)?;
    ensure!(
        manifest.schema_version == "market_tape_segment_manifest.v1",
        "unsupported market tape segment manifest"
    );
    Ok(manifest)
}

fn read_manifest_for_segment(path: &Path) -> anyhow::Result<MarketTapeSegmentManifestV1> {
    let name = path
        .file_name()
        .and_then(|name| name.to_str())
        .context("invalid market tape gzip path")?;
    let stem = name
        .strip_suffix(".market-tape-v1.gz")
        .context("invalid market tape gzip name")?;
    read_segment_manifest(path, stem)
}

fn scan_closed_segment(
    path: &Path,
    expected_feed: MarketFeedKind,
    expected_symbol: &str,
    max_frame_bytes: usize,
) -> anyhow::Result<ScanResult> {
    let bytes = load_closed_segment(path)?;
    let mut cursor = Cursor::new(bytes);
    let limit = cursor.get_ref().len() as u64;
    let mut last_sequence = 0_u64;
    let mut last_generation = 0_u64;
    let mut last_data_generation = 0_u64;
    let mut last_data_end_offset = 0_u64;
    let mut last_received_at_ms = 0_u64;
    while cursor.position() < limit {
        let offset = cursor.position();
        let (record, next) = read_complete_frame_at(&mut cursor, offset, limit, max_frame_bytes)
            .with_context(|| format!("invalid closed market tape {}", path.display()))?;
        ensure!(
            record.feed == expected_feed,
            "closed market tape feed mismatch"
        );
        ensure!(
            record.symbol == expected_symbol,
            "closed market tape symbol mismatch"
        );
        last_generation = last_generation.max(record.connection_generation);
        if let Some(identity) = record.identity {
            ensure!(
                identity.ingress_sequence > last_sequence,
                "closed market tape ingress sequence is not strictly increasing"
            );
            last_sequence = identity.ingress_sequence;
            last_data_generation = record.connection_generation;
            last_data_end_offset = next;
            last_received_at_ms =
                u64::try_from(identity.received_at.timestamp_millis()).unwrap_or(0);
        }
        cursor.set_position(next);
    }
    Ok(ScanResult {
        valid_bytes: limit,
        truncated_bytes: 0,
        last_sequence,
        last_generation,
        last_data_generation,
        last_data_end_offset,
        last_received_at_ms,
        max_segment_epoch: 0,
    })
}

fn scan_closed_segments(
    stream_directory: &Path,
    expected_feed: MarketFeedKind,
    expected_symbol: &str,
    max_frame_bytes: usize,
) -> anyhow::Result<ScanResult> {
    let paths = closed_segment_paths(stream_directory)?;
    let mut last_sequence = 0_u64;
    let mut last_generation = 0_u64;
    let mut last_data_generation = 0_u64;
    let mut last_received_at_ms = 0_u64;
    let mut valid_bytes = 0_u64;
    let mut max_segment_epoch = 0_u64;
    for (index, path) in paths.iter().enumerate() {
        let segment_name = parse_closed_segment_name(&path)?;
        max_segment_epoch = max_segment_epoch.max(segment_name.epoch);
        ensure!(
            segment_name.durable_sequence >= last_sequence,
            "closed market tape filename sequence moved backwards"
        );
        let is_last = index + 1 == paths.len();
        let is_gzip = path
            .file_name()
            .and_then(|name| name.to_str())
            .is_some_and(|name| name.ends_with(".gz"));
        let mut recovered = None;
        if is_gzip {
            let manifest = read_manifest_for_segment(path)?;
            ensure!(
                manifest.feed == expected_feed,
                "closed market tape manifest feed mismatch"
            );
            ensure!(
                manifest.symbol == expected_symbol,
                "closed market tape manifest symbol mismatch"
            );
            ensure!(
                fs::metadata(path)?.len() == manifest.gzip_bytes,
                "closed market tape gzip length mismatch"
            );
            valid_bytes = valid_bytes.saturating_add(manifest.raw_bytes);
            if let Some(manifest_sequence) = manifest.last_sequence {
                ensure!(
                    manifest_sequence == segment_name.durable_sequence,
                    "closed market tape manifest sequence does not match filename"
                );
            }
            if let Some(manifest_epoch) = manifest.segment_epoch {
                ensure!(
                    manifest_epoch == segment_name.epoch,
                    "closed market tape manifest epoch does not match filename"
                );
            }
            if is_last
                && let (Some(sequence), Some(generation), Some(received_at_ms)) = (
                    manifest.last_sequence,
                    manifest.last_generation,
                    manifest.last_received_at_ms,
                )
            {
                recovered = Some((
                    sequence,
                    generation,
                    manifest.last_data_generation.unwrap_or(0),
                    received_at_ms,
                ));
            }
        } else {
            valid_bytes = valid_bytes.saturating_add(fs::metadata(path)?.len());
        }

        if !is_gzip {
            let scan = scan_closed_segment(path, expected_feed, expected_symbol, max_frame_bytes)?;
            ensure!(
                scan.last_sequence == 0 || segment_name.durable_sequence == scan.last_sequence,
                "closed market tape filename sequence {} does not match durable content {} in {}",
                segment_name.durable_sequence,
                scan.last_sequence,
                path.display()
            );
            if is_last {
                recovered = Some((
                    segment_name.durable_sequence,
                    scan.last_generation,
                    scan.last_data_generation,
                    scan.last_received_at_ms,
                ));
            }
        } else if is_last && recovered.is_none() {
            recovered = Some((segment_name.durable_sequence, 0, 0, 0));
        }

        last_sequence = segment_name.durable_sequence;
        if let Some((sequence, generation, data_generation, received_at_ms)) = recovered {
            last_sequence = sequence;
            last_generation = generation;
            last_data_generation = data_generation;
            last_received_at_ms = received_at_ms;
        }
    }
    Ok(ScanResult {
        valid_bytes,
        truncated_bytes: 0,
        last_sequence,
        last_generation,
        last_data_generation,
        last_data_end_offset: 0,
        last_received_at_ms,
        max_segment_epoch,
    })
}

fn scan_and_recover(
    file: &mut File,
    expected_feed: MarketFeedKind,
    expected_symbol: &str,
    max_frame_bytes: usize,
    initial_sequence: u64,
    initial_generation: u64,
    initial_received_at_ms: u64,
    initial_data_generation: u64,
) -> anyhow::Result<ScanResult> {
    let file_len = file.metadata()?.len();
    let mut offset = 0_u64;
    let mut last_sequence = initial_sequence;
    let mut last_generation = initial_generation;
    let mut last_data_generation = initial_data_generation;
    let mut last_data_end_offset = 0_u64;
    let mut last_received_at_ms = initial_received_at_ms;
    while offset < file_len {
        let remaining = file_len - offset;
        if remaining < FRAME_HEADER_BYTES as u64 {
            file.set_len(offset)?;
            file.sync_data()?;
            return Ok(ScanResult {
                valid_bytes: offset,
                truncated_bytes: remaining,
                last_sequence,
                last_generation,
                last_data_generation,
                last_data_end_offset,
                last_received_at_ms,
                max_segment_epoch: 0,
            });
        }
        let (record, next) = match read_complete_frame_at(file, offset, file_len, max_frame_bytes) {
            Ok(value) => value,
            Err(error) if format!("{error:#}").contains("incomplete market tape tail") => {
                file.set_len(offset)?;
                file.sync_data()?;
                return Ok(ScanResult {
                    valid_bytes: offset,
                    truncated_bytes: file_len - offset,
                    last_sequence,
                    last_generation,
                    last_data_generation,
                    last_data_end_offset,
                    last_received_at_ms,
                    max_segment_epoch: 0,
                });
            }
            Err(error) => return Err(error),
        };
        let identity_feed = record
            .identity
            .as_ref()
            .map(|identity| identity.feed)
            .unwrap_or(expected_feed);
        let identity_symbol = record
            .identity
            .as_ref()
            .map(|identity| identity.symbol.as_str())
            .unwrap_or(expected_symbol);
        ensure!(identity_feed == expected_feed, "market tape feed mismatch");
        ensure!(
            identity_symbol == expected_symbol,
            "market tape symbol mismatch"
        );
        last_generation = last_generation.max(record.connection_generation);
        if let Some(identity) = record.identity {
            ensure!(
                identity.ingress_sequence > last_sequence,
                "market tape ingress sequence is not strictly increasing"
            );
            last_sequence = identity.ingress_sequence;
            last_data_generation = record.connection_generation;
            last_data_end_offset = next;
            last_received_at_ms =
                u64::try_from(identity.received_at.timestamp_millis()).unwrap_or(0);
        }
        offset = next;
    }
    Ok(ScanResult {
        valid_bytes: offset,
        truncated_bytes: 0,
        last_sequence,
        last_generation,
        last_data_generation,
        last_data_end_offset,
        last_received_at_ms,
        max_segment_epoch: 0,
    })
}

fn write_frame(file: &mut File, metadata: &FrameMetadataV1, payload: &[u8]) -> anyhow::Result<()> {
    let metadata_bytes =
        serde_json::to_vec(metadata).context("failed to encode market tape metadata")?;
    let metadata_len =
        u32::try_from(metadata_bytes.len()).context("market tape metadata too large")?;
    let payload_len = u32::try_from(payload.len()).context("market tape payload too large")?;
    let checksum = frame_checksum(&metadata_bytes, payload);
    file.write_all(FRAME_MAGIC)?;
    file.write_all(&metadata_len.to_be_bytes())?;
    file.write_all(&payload_len.to_be_bytes())?;
    file.write_all(&checksum)?;
    file.write_all(&metadata_bytes)?;
    file.write_all(payload)?;
    Ok(())
}

fn read_complete_frame_at<R: Read + Seek>(
    file: &mut R,
    offset: u64,
    committed_limit: u64,
    max_frame_bytes: usize,
) -> anyhow::Result<(CommittedMarketRawFrame, u64)> {
    ensure!(
        committed_limit.saturating_sub(offset) >= FRAME_HEADER_BYTES as u64,
        "incomplete market tape tail"
    );
    file.seek(SeekFrom::Start(offset))?;
    let mut header = [0_u8; FRAME_HEADER_BYTES];
    file.read_exact(&mut header)?;
    ensure!(
        &header[..8] == FRAME_MAGIC,
        "market tape frame magic mismatch at {offset}"
    );
    let metadata_len = u32::from_be_bytes(header[8..12].try_into().unwrap()) as usize;
    let payload_len = u32::from_be_bytes(header[12..16].try_into().unwrap()) as usize;
    ensure!(
        payload_len <= max_frame_bytes,
        "market tape frame exceeds configured maximum"
    );
    ensure!(
        metadata_len <= 1024 * 1024,
        "market tape metadata exceeds safety limit"
    );
    let total = FRAME_HEADER_BYTES
        .checked_add(metadata_len)
        .and_then(|value| value.checked_add(payload_len))
        .context("market tape frame length overflow")?;
    ensure!(
        offset.saturating_add(total as u64) <= committed_limit,
        "incomplete market tape tail"
    );
    let mut metadata_bytes = vec![0_u8; metadata_len];
    let mut payload = vec![0_u8; payload_len];
    file.read_exact(&mut metadata_bytes)?;
    file.read_exact(&mut payload)?;
    let expected_checksum = &header[16..48];
    ensure!(
        expected_checksum == frame_checksum(&metadata_bytes, &payload),
        "market tape frame checksum mismatch at {offset}"
    );
    let metadata: FrameMetadataV1 =
        serde_json::from_slice(&metadata_bytes).context("invalid market tape metadata")?;
    ensure!(
        metadata.schema_version == MARKET_RAW_FRAME_SCHEMA_V1,
        "unsupported market tape schema {}",
        metadata.schema_version
    );
    ensure!(
        metadata.payload_len == payload.len(),
        "market tape payload length mismatch"
    );
    ensure!(
        metadata.payload_sha256 == sha256_hex(&payload),
        "market tape payload checksum mismatch"
    );
    let identity = match (metadata.ingress_sequence, metadata.received_at) {
        (Some(sequence), Some(received_at)) => Some(MarketFrameIdentityV1::new(
            metadata.feed,
            metadata.symbol.clone(),
            sequence,
            metadata.connection_generation,
            received_at,
        )?),
        (None, None) => None,
        _ => anyhow::bail!("market tape identity fields are incomplete"),
    };
    if metadata.kind == MarketRawRecordKindV1::Data {
        ensure!(identity.is_some(), "market tape data frame has no identity");
        ensure!(
            metadata.source.is_some(),
            "market tape data frame has no source"
        );
    }
    let payload = match metadata.payload_kind {
        RawPayloadKind::None => {
            ensure!(payload.is_empty(), "none market tape payload is not empty");
            RawMarketPayload::None
        }
        RawPayloadKind::Text => RawMarketPayload::Text(payload),
        RawPayloadKind::Binary => RawMarketPayload::Binary(payload),
    };
    Ok((
        CommittedMarketRawFrame {
            kind: metadata.kind,
            feed: metadata.feed,
            symbol: metadata.symbol,
            connection_generation: metadata.connection_generation,
            identity,
            durable_at: metadata.durable_at,
            source: metadata.source,
            payload,
            payload_sha256: metadata.payload_sha256,
            reason: metadata.reason,
        },
        offset + total as u64,
    ))
}

fn frame_checksum(metadata: &[u8], payload: &[u8]) -> [u8; 32] {
    let mut digest = Sha256::new();
    digest.update(metadata);
    digest.update(payload);
    digest.finalize().into()
}

fn sha256_hex(bytes: &[u8]) -> String {
    let mut digest = Sha256::new();
    digest.update(bytes);
    digest
        .finalize()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

fn read_checkpoint(path: &Path) -> anyhow::Result<u64> {
    match fs::read_to_string(path) {
        Ok(value) => value
            .trim()
            .parse()
            .with_context(|| format!("invalid market tape checkpoint {}", path.display())),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(0),
        Err(error) => Err(error).with_context(|| format!("failed to read {}", path.display())),
    }
}

fn persist_checkpoint(path: &Path, sequence: u64) -> anyhow::Result<()> {
    let temporary = path.with_extension("checkpoint.tmp");
    {
        let mut file = OpenOptions::new()
            .create(true)
            .truncate(true)
            .write(true)
            .open(&temporary)?;
        writeln!(file, "{sequence}")?;
        file.sync_data()?;
    }
    fs::rename(&temporary, path)?;
    if let Some(parent) = path.parent() {
        File::open(parent)?.sync_data()?;
    }
    Ok(())
}

fn now_epoch_ms() -> u64 {
    Utc::now().timestamp_millis().max(0) as u64
}

fn directory_size(root: &Path) -> anyhow::Result<u64> {
    let mut total = 0_u64;
    let mut pending = vec![root.to_path_buf()];
    while let Some(directory) = pending.pop() {
        for entry in fs::read_dir(&directory)
            .with_context(|| format!("failed to inspect market tape {}", directory.display()))?
        {
            let entry = entry?;
            let file_type = entry.file_type()?;
            if file_type.is_dir() {
                pending.push(entry.path());
            } else if file_type.is_file() {
                total = total.saturating_add(entry.metadata()?.len());
            }
        }
    }
    Ok(total)
}

fn cleanup_expired_verified_segments(root: &Path, retention_days: u64) -> anyhow::Result<()> {
    let _maintenance = ARCHIVE_MAINTENANCE_LOCK
        .get_or_init(|| Mutex::new(()))
        .lock()
        .unwrap();
    cleanup_expired_verified_segments_locked(root, retention_days)
}

fn cleanup_expired_verified_segments_locked(
    root: &Path,
    retention_days: u64,
) -> anyhow::Result<()> {
    let cutoff =
        Utc::now() - chrono::Duration::days(i64::try_from(retention_days).unwrap_or(i64::MAX));
    let mut pending = vec![root.to_path_buf()];
    let mut manifests = Vec::new();
    let mut deletion_markers = Vec::new();
    while let Some(directory) = pending.pop() {
        for entry in fs::read_dir(&directory)? {
            let entry = entry?;
            if entry.file_type()?.is_dir() {
                pending.push(entry.path());
            } else if entry
                .file_name()
                .to_str()
                .is_some_and(|name| name.ends_with(".manifest.json"))
            {
                manifests.push(entry.path());
            } else if entry
                .file_name()
                .to_str()
                .is_some_and(|name| name.ends_with(".retention-delete.json"))
            {
                deletion_markers.push(entry.path());
            }
        }
    }
    for marker_path in deletion_markers {
        let name = marker_path
            .file_name()
            .and_then(|name| name.to_str())
            .context("invalid market tape retention marker name")?;
        let stem = name
            .strip_suffix(".retention-delete.json")
            .context("invalid market tape retention marker suffix")?;
        let gzip_path = marker_path.with_file_name(format!("{stem}.market-tape-v1.gz"));
        if gzip_path.exists() {
            fs::remove_file(&gzip_path)?;
        }
        fs::remove_file(&marker_path)?;
        if let Some(parent) = marker_path.parent() {
            File::open(parent)?.sync_data()?;
        }
    }
    for manifest_path in manifests {
        let manifest: MarketTapeSegmentManifestV1 =
            serde_json::from_slice(&fs::read(&manifest_path)?)?;
        ensure!(
            manifest.schema_version == "market_tape_segment_manifest.v1",
            "unsupported market tape segment manifest"
        );
        if manifest.closed_at >= cutoff {
            continue;
        }
        let name = manifest_path
            .file_name()
            .and_then(|name| name.to_str())
            .context("invalid market tape manifest name")?;
        let stem = name
            .strip_suffix(".manifest.json")
            .context("invalid market tape manifest suffix")?;
        let gzip_path = manifest_path.with_file_name(format!("{stem}.market-tape-v1.gz"));
        if !gzip_path.exists() {
            // Retention used to remove the verified gzip before its manifest.
            // A shutdown between those two operations leaves only metadata for
            // an already expired segment. Preserve that evidence under an
            // explicit quarantine name instead of blocking every future open
            // or silently treating it as a readable segment.
            let quarantined =
                manifest_path.with_file_name(format!("{stem}.retention-orphan.json"));
            ensure!(
                !quarantined.exists(),
                "market tape retention quarantine already exists"
            );
            fs::rename(&manifest_path, &quarantined)?;
            if let Some(parent) = quarantined.parent() {
                File::open(parent)?.sync_data()?;
            }
            warn!(
                event_code = "market.tape.retention_orphan_quarantined",
                manifest = %quarantined.display(),
                "quarantined expired market tape metadata after interrupted retention cleanup"
            );
            continue;
        }
        verify_published_gzip_identity(&gzip_path, &manifest)?;
        let deletion_marker =
            manifest_path.with_file_name(format!("{stem}.retention-delete.json"));
        ensure!(
            !deletion_marker.exists(),
            "market tape retention deletion marker already exists"
        );
        fs::rename(&manifest_path, &deletion_marker)?;
        if let Some(parent) = deletion_marker.parent() {
            File::open(parent)?.sync_data()?;
        }
        fs::remove_file(&gzip_path)?;
        fs::remove_file(&deletion_marker)?;
        if let Some(parent) = deletion_marker.parent() {
            File::open(parent)?.sync_data()?;
        }
    }
    Ok(())
}

fn verify_published_gzip_identity(
    gzip_path: &Path,
    manifest: &MarketTapeSegmentManifestV1,
) -> anyhow::Result<()> {
    ensure!(
        manifest.schema_version == "market_tape_segment_manifest.v1",
        "unsupported market tape segment manifest"
    );
    ensure!(
        fs::metadata(gzip_path)?.len() == manifest.gzip_bytes,
        "expired market tape gzip length mismatch"
    );
    ensure!(
        sha256_file(gzip_path)? == manifest.gzip_sha256,
        "expired market tape gzip checksum mismatch"
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    async fn shutdown_fixture() -> (
        PathBuf,
        MarketTapeSet,
        MarketTapeGuard,
        MarketTapeReader,
        MarketFrameIdentityV1,
    ) {
        let root = std::env::temp_dir().join(format!(
            "market-tape-shutdown-race-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let (set, guard) = MarketTapeSet::open(
            MarketTapeSettings {
                root: root.clone(),
                minimum_free_disk_bytes: 1,
                ..MarketTapeSettings::default()
            },
            ProcessIdentity::with_ids("test", "session", "run"),
        )
        .unwrap();
        let ingress = set.ingress(MarketFeedKind::BookTicker, "BTCUSDT").unwrap();
        let generation = ingress.start_generation().await.unwrap();
        let identity = ingress
            .append(
                generation,
                Utc::now(),
                MarketFrameSourceV1::WebSocket,
                RawMarketPayload::Text(b"test".to_vec()),
            )
            .await
            .unwrap();
        let mut reader = set.reader(MarketFeedKind::BookTicker, "BTCUSDT").unwrap();
        reader.next_committed().await.unwrap().unwrap();
        (root, set, guard, reader, identity)
    }

    #[tokio::test]
    async fn shutdown_final_ack_between_check_and_wait_is_not_lost() {
        let (root, set, guard, mut reader, identity) = shutdown_fixture().await;
        let state = set
            .ingress(MarketFeedKind::BookTicker, "BTCUSDT")
            .unwrap()
            .state;
        *state.shutdown_after_drain_check.lock().unwrap() = Some(Box::new(move || {
            reader.ack_consumed(&identity).unwrap();
            reader.flush_checkpoint().unwrap();
        }));
        let result = tokio::time::timeout(Duration::from_millis(500), guard.shutdown()).await;
        // Always stop the isolated writer, even when the assertion below is red.
        if result.is_err() {
            state.fail(MarketTapeFailureKind::Shutdown, "test cleanup");
            if let Some(join) = state.join.lock().unwrap().take() {
                join.join().unwrap();
            }
        }
        fs::remove_dir_all(root).unwrap();
        result
            .expect("final ack was lost: drained writer waited without another notification")
            .unwrap();
    }

    #[tokio::test]
    async fn shutdown_real_drain_timeout_preserves_feed_stage_and_cursors() {
        let (root, set, guard, _reader, _) = shutdown_fixture().await;
        // Own the real thread join in this timeout fixture: the production
        // guard's deadline is deliberately exhausted, not a cleanup guarantee.
        let state = set
            .ingress(MarketFeedKind::BookTicker, "BTCUSDT")
            .unwrap()
            .state;
        let writer = state.join.lock().unwrap().take().unwrap();
        tokio::time::pause();
        let error = guard.shutdown().await.unwrap_err().to_string();
        tokio::time::resume();
        tokio::time::timeout(
            Duration::from_secs(2),
            tokio::task::spawn_blocking(move || writer.join()),
        )
        .await
        .unwrap()
        .unwrap()
        .unwrap();
        fs::remove_dir_all(root).unwrap();
        assert!(error.contains("stage=drain"), "{error}");
        assert!(
            error.contains("book_ticker") && error.contains("BTCUSDT"),
            "{error}"
        );
        assert!(
            error.contains("received=1, durable=1, consumed=0"),
            "{error}"
        );
    }

    #[test]
    fn research_archive_visitor_rejects_active_and_truncated_input() {
        assert!(
            visit_archived_market_frames(
                Path::new("active.market-tape-v1"),
                MarketFeedKind::AggTrade,
                "BTCUSDT",
                |_| Ok(())
            )
            .is_err()
        );
        let mut called = false;
        assert!(
            visit_verified_market_bytes(
                b"MKTAPE01".to_vec(),
                MarketFeedKind::AggTrade,
                "BTCUSDT",
                &mut |_| {
                    called = true;
                    Ok(())
                }
            )
            .is_err()
        );
        assert!(!called);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn concurrent_ingress_sequences_follow_persisted_order() {
        let root = std::env::temp_dir().join(format!(
            "market-tape-concurrent-order-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let settings = MarketTapeSettings {
            root: root.clone(),
            commit_interval: Duration::from_millis(1),
            batch_max_frames: 64,
            minimum_free_disk_bytes: 1,
            ..MarketTapeSettings::default()
        };
        let (set, guard) = MarketTapeSet::open(
            settings.clone(),
            ProcessIdentity::with_ids("test", "session", "run"),
        )
        .unwrap();
        let ingress = set.ingress(MarketFeedKind::AggTrade, "BTCUSDT").unwrap();
        let generation = ingress.start_generation().await.unwrap();
        const FRAMES: usize = 4_096;
        let barrier = Arc::new(tokio::sync::Barrier::new(FRAMES + 1));
        let mut tasks = Vec::with_capacity(FRAMES);
        for index in 0..FRAMES {
            let ingress = ingress.clone();
            let barrier = barrier.clone();
            tasks.push(tokio::spawn(async move {
                barrier.wait().await;
                let source = if index % 2 == 0 {
                    MarketFrameSourceV1::WebSocket
                } else {
                    MarketFrameSourceV1::RestRecovery
                };
                ingress
                    .append(
                        generation,
                        Utc::now(),
                        source,
                        RawMarketPayload::Text(format!("frame-{index}").into_bytes()),
                    )
                    .await
            }));
        }
        barrier.wait().await;
        for task in tasks {
            task.await.unwrap().unwrap();
        }
        ingress
            .end_generation(generation, "test complete")
            .await
            .unwrap();
        guard.shutdown().await.unwrap();

        let active_path = root
            .join(MarketFeedKind::AggTrade.as_str())
            .join("BTCUSDT")
            .join("active.market-tape-v1");
        let mut file = OpenOptions::new()
            .read(true)
            .write(true)
            .open(&active_path)
            .unwrap();
        let scan = scan_and_recover(
            &mut file,
            MarketFeedKind::AggTrade,
            "BTCUSDT",
            settings.max_frame_bytes,
            0,
            0,
            0,
            0,
        )
        .unwrap();
        assert_eq!(scan.last_sequence, FRAMES as u64);
        fs::remove_dir_all(root).unwrap();
    }

    #[tokio::test]
    async fn sync_failure_rolls_back_batch_and_shutdown_does_not_hang() {
        let root = std::env::temp_dir().join(format!(
            "market-tape-sync-rollback-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let settings = MarketTapeSettings {
            root: root.clone(),
            minimum_free_disk_bytes: 1,
            ..MarketTapeSettings::default()
        };
        let (set, guard) = MarketTapeSet::open(
            settings,
            ProcessIdentity::with_ids("test", "session", "run"),
        )
        .unwrap();
        let ingress = set.ingress(MarketFeedKind::BookTicker, "BTCUSDT").unwrap();
        let generation = ingress.start_generation().await.unwrap();
        let durable_len = fs::metadata(ingress.active_path()).unwrap().len();

        ingress
            .state
            .fail_next_sync_for_test
            .store(true, Ordering::Release);
        let error = ingress
            .append(
                generation,
                Utc::now(),
                MarketFrameSourceV1::WebSocket,
                RawMarketPayload::Text(b"must-not-survive".to_vec()),
            )
            .await
            .unwrap_err();
        assert!(format!("{error:#}").contains("injected sync failure"));

        let shutdown = tokio::time::timeout(Duration::from_secs(1), guard.shutdown())
            .await
            .expect("failed writer must terminate promptly");
        assert!(
            shutdown.is_err(),
            "fatal writer failure must reach shutdown"
        );
        assert_eq!(
            fs::metadata(ingress.active_path()).unwrap().len(),
            durable_len,
            "failed batch must be truncated back to the previous durable offset"
        );
        let health = set.health_snapshot();
        assert_eq!(health.streams[0].sync_errors, 1);
        assert_eq!(health.streams[0].write_errors, 0);
        assert_eq!(health.streams[0].backpressure_failures, 0);
        assert_eq!(health.streams[0].uncommitted_events, 0);
        assert_eq!(health.streams[0].oldest_uncommitted_age_ms, None);
        assert!(ingress.state.closed.load(Ordering::Acquire));
        fs::remove_dir_all(root).unwrap();
    }

    #[tokio::test]
    async fn fatal_failure_wakes_an_idle_writer_before_shutdown() {
        let root = std::env::temp_dir().join(format!(
            "market-tape-fatal-wakeup-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let settings = MarketTapeSettings {
            root: root.clone(),
            minimum_free_disk_bytes: 1,
            ..MarketTapeSettings::default()
        };
        let (set, guard) = MarketTapeSet::open(
            settings,
            ProcessIdentity::with_ids("test", "session", "run"),
        )
        .unwrap();
        let ingress = set.ingress(MarketFeedKind::BookTicker, "BTCUSDT").unwrap();

        ingress.state.fail(
            MarketTapeFailureKind::Backpressure,
            "injected external failure",
        );
        let health = set.health_snapshot();
        assert_eq!(health.streams[0].backpressure_failures, 1);
        assert_eq!(health.streams[0].sync_errors, 0);
        tokio::time::timeout(Duration::from_secs(1), async {
            loop {
                let finished = ingress
                    .state
                    .join
                    .lock()
                    .unwrap()
                    .as_ref()
                    .is_some_and(JoinHandle::is_finished);
                if finished {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .expect("fatal failure must wake and stop an idle writer");

        let shutdown = guard.shutdown().await;
        assert!(shutdown.is_err(), "fatal failure must reach shutdown");
        fs::remove_dir_all(root).unwrap();
    }

    #[tokio::test]
    async fn rejected_queued_command_clears_oldest_uncommitted_marker() {
        let root = std::env::temp_dir().join(format!(
            "market-tape-rejected-command-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let settings = MarketTapeSettings {
            root: root.clone(),
            minimum_free_disk_bytes: 1,
            ..MarketTapeSettings::default()
        };
        let (set, guard) = MarketTapeSet::open(
            settings,
            ProcessIdentity::with_ids("test", "session", "run"),
        )
        .unwrap();
        let ingress = set.ingress(MarketFeedKind::BookTicker, "BTCUSDT").unwrap();
        ingress.state.uncommitted_events.store(1, Ordering::Release);
        ingress
            .state
            .oldest_uncommitted_epoch_ms
            .store(now_epoch_ms(), Ordering::Release);
        ingress.state.queue_bytes.store(1, Ordering::Release);
        let permit = ingress
            .state
            .byte_budget
            .clone()
            .acquire_owned()
            .await
            .unwrap();
        let command = WriterCommand::Append {
            metadata: FrameMetadataV1::for_control(
                &ingress.state,
                MarketRawRecordKindV1::Recovery,
                1,
                Some("test".to_string()),
            ),
            payload: RawMarketPayload::None,
            queued_at: Instant::now(),
            queue_bytes: 1,
            _permit: permit,
            _command_permit: None,
            completion: None,
        };

        complete_command_failed(&ingress.state, command, "injected rejection");
        assert_eq!(
            ingress
                .state
                .oldest_uncommitted_epoch_ms
                .load(Ordering::Acquire),
            0
        );
        assert_eq!(ingress.state.uncommitted_events.load(Ordering::Acquire), 0);

        guard.shutdown().await.unwrap();
        fs::remove_dir_all(root).unwrap();
    }

    #[tokio::test]
    async fn final_sync_failure_rolls_back_generation_end_and_is_classified() {
        let root = std::env::temp_dir().join(format!(
            "market-tape-final-sync-rollback-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let settings = MarketTapeSettings {
            root: root.clone(),
            minimum_free_disk_bytes: 1,
            ..MarketTapeSettings::default()
        };
        let (set, guard) = MarketTapeSet::open(
            settings,
            ProcessIdentity::with_ids("test", "session", "run"),
        )
        .unwrap();
        let ingress = set.ingress(MarketFeedKind::BookTicker, "BTCUSDT").unwrap();
        ingress.start_generation().await.unwrap();
        let durable_len = fs::metadata(ingress.active_path()).unwrap().len();
        ingress
            .state
            .fail_next_sync_for_test
            .store(true, Ordering::Release);

        let shutdown = tokio::time::timeout(Duration::from_secs(1), guard.shutdown())
            .await
            .expect("failed final sync must not hang shutdown");
        assert!(shutdown.is_err());
        assert_eq!(
            fs::metadata(ingress.active_path()).unwrap().len(),
            durable_len
        );
        let health = set.health_snapshot();
        assert_eq!(health.streams[0].shutdown_errors, 1);
        assert_eq!(health.streams[0].sync_errors, 0);
        fs::remove_dir_all(root).unwrap();
    }

    #[tokio::test]
    async fn reader_marks_connection_generation_transition_before_new_data_is_consumed() {
        let root = std::env::temp_dir().join(format!(
            "market-tape-generation-transition-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let settings = MarketTapeSettings {
            root: root.clone(),
            minimum_free_disk_bytes: 1,
            ..MarketTapeSettings::default()
        };
        let (set, guard) = MarketTapeSet::open(
            settings,
            ProcessIdentity::with_ids("test", "session", "run"),
        )
        .unwrap();
        let ingress = set.ingress(MarketFeedKind::BookTicker, "BTCUSDT").unwrap();
        let mut reader = set.reader(MarketFeedKind::BookTicker, "BTCUSDT").unwrap();
        let first_generation = ingress.start_generation().await.unwrap();
        ingress
            .append(
                first_generation,
                Utc::now(),
                MarketFrameSourceV1::WebSocket,
                RawMarketPayload::Text(b"first".to_vec()),
            )
            .await
            .unwrap();
        ingress
            .end_generation(first_generation, "gap")
            .await
            .unwrap();
        let second_generation = ingress.start_generation().await.unwrap();
        ingress
            .append(
                second_generation,
                Utc::now(),
                MarketFrameSourceV1::WebSocket,
                RawMarketPayload::Text(b"second".to_vec()),
            )
            .await
            .unwrap();

        let first = reader.next_committed().await.unwrap().unwrap();
        assert_eq!(reader.take_generation_transition(), None);
        reader
            .ack_consumed(first.identity.as_ref().unwrap())
            .unwrap();
        let second = reader.next_committed().await.unwrap().unwrap();
        assert_eq!(
            reader.take_generation_transition(),
            Some((first_generation, second_generation))
        );
        reader
            .ack_consumed(second.identity.as_ref().unwrap())
            .unwrap();
        reader.flush_checkpoint().unwrap();
        ingress
            .end_generation(second_generation, "done")
            .await
            .unwrap();
        guard.shutdown().await.unwrap();
        fs::remove_dir_all(root).unwrap();
    }

    #[tokio::test]
    async fn restart_keeps_last_data_generation_across_control_only_segments() {
        let root = std::env::temp_dir().join(format!(
            "market-tape-restart-generation-transition-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let settings = MarketTapeSettings {
            root: root.clone(),
            segment_max_bytes: 1,
            minimum_free_disk_bytes: 1,
            ..MarketTapeSettings::default()
        };

        let first_generation;
        {
            let (set, guard) = MarketTapeSet::open(
                settings.clone(),
                ProcessIdentity::with_ids("test", "session", "run-one"),
            )
            .unwrap();
            let ingress = set.ingress(MarketFeedKind::BookTicker, "BTCUSDT").unwrap();
            let mut reader = set.reader(MarketFeedKind::BookTicker, "BTCUSDT").unwrap();
            first_generation = ingress.start_generation().await.unwrap();
            let identity = ingress
                .append(
                    first_generation,
                    Utc::now(),
                    MarketFrameSourceV1::WebSocket,
                    RawMarketPayload::Text(b"first".to_vec()),
                )
                .await
                .unwrap();
            let frame = reader.next_committed().await.unwrap().unwrap();
            assert_eq!(frame.identity.as_ref(), Some(&identity));
            reader.ack_consumed(&identity).unwrap();
            reader.flush_checkpoint().unwrap();
            ingress
                .end_generation(first_generation, "gap")
                .await
                .unwrap();

            let control_only_generation = ingress.start_generation().await.unwrap();
            ingress
                .end_generation(control_only_generation, "no data")
                .await
                .unwrap();
            guard.shutdown().await.unwrap();
        }

        let (set, guard) = MarketTapeSet::open(
            settings,
            ProcessIdentity::with_ids("test", "session", "run-two"),
        )
        .unwrap();
        let ingress = set.ingress(MarketFeedKind::BookTicker, "BTCUSDT").unwrap();
        let mut reader = set.reader(MarketFeedKind::BookTicker, "BTCUSDT").unwrap();
        let restarted_generation = ingress.start_generation().await.unwrap();
        let identity = ingress
            .append(
                restarted_generation,
                Utc::now(),
                MarketFrameSourceV1::WebSocket,
                RawMarketPayload::Text(b"after-restart".to_vec()),
            )
            .await
            .unwrap();
        let frame = reader.next_committed().await.unwrap().unwrap();
        assert_eq!(frame.identity.as_ref(), Some(&identity));
        assert_eq!(
            reader.take_generation_transition(),
            Some((first_generation, restarted_generation))
        );
        reader.ack_consumed(&identity).unwrap();
        reader.flush_checkpoint().unwrap();
        ingress
            .end_generation(restarted_generation, "done")
            .await
            .unwrap();
        guard.shutdown().await.unwrap();
        fs::remove_dir_all(root).unwrap();
    }

    #[tokio::test]
    async fn reader_does_not_apply_recovered_offset_after_preopen_rotation() {
        let root = std::env::temp_dir().join(format!(
            "market-tape-reader-fast-resume-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let settings = MarketTapeSettings {
            root: root.clone(),
            segment_max_bytes: 1,
            minimum_free_disk_bytes: 1,
            ..MarketTapeSettings::default()
        };
        let first_generation;
        {
            let (set, guard) = MarketTapeSet::open(
                settings.clone(),
                ProcessIdentity::with_ids("test", "session", "run-one"),
            )
            .unwrap();
            let ingress = set.ingress(MarketFeedKind::BookTicker, "BTCUSDT").unwrap();
            let mut reader = set.reader(MarketFeedKind::BookTicker, "BTCUSDT").unwrap();
            first_generation = ingress.start_generation().await.unwrap();
            let identity = ingress
                .append(
                    first_generation,
                    Utc::now(),
                    MarketFrameSourceV1::WebSocket,
                    RawMarketPayload::Text(b"consumed".to_vec()),
                )
                .await
                .unwrap();
            let frame = reader.next_committed().await.unwrap().unwrap();
            assert_eq!(frame.identity.as_ref(), Some(&identity));
            reader.ack_consumed(&identity).unwrap();
            reader.flush_checkpoint().unwrap();
            ingress
                .end_generation(first_generation, "done")
                .await
                .unwrap();
            guard.shutdown().await.unwrap();
        }

        let (set, guard) = MarketTapeSet::open(
            settings,
            ProcessIdentity::with_ids("test", "session", "run-two"),
        )
        .unwrap();
        let ingress = set.ingress(MarketFeedKind::BookTicker, "BTCUSDT").unwrap();
        let restarted_generation = ingress.start_generation().await.unwrap();
        let appended = ingress
            .append(
                restarted_generation,
                Utc::now(),
                MarketFrameSourceV1::WebSocket,
                RawMarketPayload::Text(b"committed-before-reader-open".to_vec()),
            )
            .await
            .unwrap();
        let mut reader = set.reader(MarketFeedKind::BookTicker, "BTCUSDT").unwrap();
        assert!(reader.offset < reader.state.durable_offset.load(Ordering::Acquire));
        let frame = reader.next_committed().await.unwrap().unwrap();
        assert_eq!(frame.identity.as_ref(), Some(&appended));
        assert_eq!(
            reader.take_generation_transition(),
            Some((first_generation, restarted_generation))
        );
        reader.ack_consumed(&appended).unwrap();
        reader.flush_checkpoint().unwrap();
        ingress
            .end_generation(restarted_generation, "done")
            .await
            .unwrap();
        guard.shutdown().await.unwrap();
        fs::remove_dir_all(root).unwrap();
    }

    #[tokio::test]
    async fn reader_resumes_after_checkpointed_data_without_skipping_active_control_tail() {
        let root = std::env::temp_dir().join(format!(
            "market-tape-reader-control-resume-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let settings = MarketTapeSettings {
            root: root.clone(),
            minimum_free_disk_bytes: 1,
            ..MarketTapeSettings::default()
        };
        {
            let (set, guard) = MarketTapeSet::open(
                settings.clone(),
                ProcessIdentity::with_ids("test", "session", "run-one"),
            )
            .unwrap();
            let ingress = set.ingress(MarketFeedKind::BookTicker, "BTCUSDT").unwrap();
            let mut reader = set.reader(MarketFeedKind::BookTicker, "BTCUSDT").unwrap();
            let generation = ingress.start_generation().await.unwrap();
            let identity = ingress
                .append(
                    generation,
                    Utc::now(),
                    MarketFrameSourceV1::WebSocket,
                    RawMarketPayload::Text(b"consumed".to_vec()),
                )
                .await
                .unwrap();
            let frame = reader.next_committed().await.unwrap().unwrap();
            assert_eq!(frame.identity.as_ref(), Some(&identity));
            reader.ack_consumed(&identity).unwrap();
            reader.flush_checkpoint().unwrap();
            ingress.end_generation(generation, "done").await.unwrap();
            guard.shutdown().await.unwrap();
        }

        let (set, guard) = MarketTapeSet::open(
            settings,
            ProcessIdentity::with_ids("test", "session", "run-two"),
        )
        .unwrap();
        set.ingress(MarketFeedKind::BookTicker, "BTCUSDT").unwrap();
        let mut reader = set.reader(MarketFeedKind::BookTicker, "BTCUSDT").unwrap();
        assert!(reader.offset < reader.state.durable_offset.load(Ordering::Acquire));
        let record = reader.next_record().await.unwrap().unwrap();
        assert_eq!(record.kind, MarketRawRecordKindV1::GenerationEnded);
        guard.shutdown().await.unwrap();
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn retention_cleanup_quarantines_expired_manifest_when_gzip_is_already_gone() {
        let root = std::env::temp_dir().join(format!(
            "market-tape-retention-orphan-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let closed = root.join("book_ticker/BTCUSDT/closed");
        fs::create_dir_all(&closed).unwrap();
        let stem = "segment-000001-20200101T000000.000Z-00000000000000000001";
        let manifest_path = closed.join(format!("{stem}.manifest.json"));
        let quarantined_path = closed.join(format!("{stem}.retention-orphan.json"));
        let manifest = MarketTapeSegmentManifestV1 {
            schema_version: "market_tape_segment_manifest.v1".to_string(),
            feed: MarketFeedKind::BookTicker,
            symbol: "BTCUSDT".to_string(),
            raw_bytes: 123,
            raw_sha256: "raw".to_string(),
            gzip_bytes: 45,
            gzip_sha256: "gzip".to_string(),
            closed_at: Utc::now() - chrono::Duration::days(8),
            last_sequence: Some(1),
            last_generation: Some(1),
            last_data_generation: Some(1),
            last_received_at_ms: Some(1),
            segment_epoch: Some(1),
        };
        let bytes = serde_json::to_vec_pretty(&manifest).unwrap();
        fs::write(&manifest_path, &bytes).unwrap();

        cleanup_expired_verified_segments(&root, 7).unwrap();

        assert!(!manifest_path.exists());
        assert_eq!(fs::read(quarantined_path).unwrap(), bytes);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn retention_cleanup_finishes_an_interrupted_delete_marker() {
        let root = std::env::temp_dir().join(format!(
            "market-tape-retention-delete-marker-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let closed = root.join("book_ticker/BTCUSDT/closed");
        fs::create_dir_all(&closed).unwrap();
        let stem = "segment-000001-20200101T000000.000Z-00000000000000000001";
        let marker = closed.join(format!("{stem}.retention-delete.json"));
        fs::write(&marker, b"verified deletion intent").unwrap();

        cleanup_expired_verified_segments(&root, 7).unwrap();

        assert!(!marker.exists());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn retention_cleanup_verifies_published_gzip_identity_without_reinflating() {
        let root = std::env::temp_dir().join(format!(
            "market-tape-retention-gzip-identity-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let closed = root.join("book_ticker/BTCUSDT/closed");
        fs::create_dir_all(&closed).unwrap();
        let stem = "segment-000001-20200101T000000.000Z-00000000000000000001";
        let manifest_path = closed.join(format!("{stem}.manifest.json"));
        let gzip_path = closed.join(format!("{stem}.market-tape-v1.gz"));
        // Publication already proved that gzip decodes to raw_sha256. On
        // retention, matching the immutable compressed length and digest is
        // sufficient and avoids inflating every old 256 MiB partition during
        // process startup.
        let published_gzip = b"published-and-previously-verified-gzip";
        fs::write(&gzip_path, published_gzip).unwrap();
        let manifest = MarketTapeSegmentManifestV1 {
            schema_version: "market_tape_segment_manifest.v1".to_string(),
            feed: MarketFeedKind::BookTicker,
            symbol: "BTCUSDT".to_string(),
            raw_bytes: 268_435_456,
            raw_sha256: "verified-at-publication".to_string(),
            gzip_bytes: published_gzip.len() as u64,
            gzip_sha256: sha256_hex(published_gzip),
            closed_at: Utc::now() - chrono::Duration::days(8),
            last_sequence: Some(1),
            last_generation: Some(1),
            last_data_generation: Some(1),
            last_received_at_ms: Some(1),
            segment_epoch: Some(1),
        };
        fs::write(&manifest_path, serde_json::to_vec_pretty(&manifest).unwrap()).unwrap();

        cleanup_expired_verified_segments(&root, 7).unwrap();

        assert!(!manifest_path.exists());
        assert!(!gzip_path.exists());
        fs::remove_dir_all(root).unwrap();
    }
}
