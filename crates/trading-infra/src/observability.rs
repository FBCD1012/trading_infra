#[cfg(unix)]
use std::os::fd::AsRawFd;
use std::{
    collections::{BTreeMap, HashMap, HashSet, VecDeque},
    fs::{self, File, OpenOptions},
    io::{BufRead, BufReader, BufWriter, Read, Seek, SeekFrom, Write},
    ops::Deref,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex, OnceLock, RwLock,
        atomic::{AtomicBool, AtomicU64, Ordering},
        mpsc::{self, RecvTimeoutError, SyncSender, TrySendError},
    },
    thread::JoinHandle,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use anyhow::{Context, Result, anyhow};
use chrono::{SecondsFormat, Utc};
use flate2::{Compression, read::GzDecoder, write::GzEncoder};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tracing::{Event, Subscriber, field::Visit};
use tracing_subscriber::{
    EnvFilter, Layer as SubscriberLayer, layer::Context as LayerContext, prelude::*,
    registry::LookupSpan, util::SubscriberInitExt,
};

pub mod compute;

pub const OBSERVABILITY_EVENT_SCHEMA_V1: &str = "observability_event.v1";
const MAX_DUPLICATE_ERROR_KEYS: usize = 4_096;
static CURRENT_PROCESS_IDENTITY: OnceLock<RwLock<Option<ProcessIdentity>>> = OnceLock::new();

#[derive(Debug, Clone)]
pub struct ObservabilitySettings {
    pub directory: PathBuf,
    pub debug_sample_interval: Duration,
    pub duplicate_error_window: Duration,
    pub trace_max_duration: Duration,
    pub retention_days: u64,
    pub max_total_bytes: u64,
    pub queue_capacity: usize,
    pub debug_enabled: bool,
    pub terminal_enabled: bool,
    pub minimum_free_bytes: u64,
}

impl Default for ObservabilitySettings {
    fn default() -> Self {
        Self {
            directory: PathBuf::from("logs/observability"),
            debug_sample_interval: Duration::from_secs(1),
            duplicate_error_window: Duration::from_secs(60),
            trace_max_duration: Duration::from_secs(15 * 60),
            retention_days: 7,
            max_total_bytes: 2 * 1024 * 1024 * 1024,
            queue_capacity: 8_192,
            debug_enabled: true,
            terminal_enabled: true,
            minimum_free_bytes: 1024 * 1024 * 1024,
        }
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ObservabilityLayer {
    Market,
    Compute,
    Analysis,
    Research,
    Runtime,
    Infrastructure,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ModuleKind {
    MarketSource,
    Calculator,
    Analyzer,
    ResearchTask,
    Gateway,
    Runtime,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum HealthState {
    Starting,
    Healthy,
    Degraded,
    Recovering,
    Unavailable,
    Stopped,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ProcessIdentity {
    pub service: String,
    pub session_id: String,
    pub run_id: String,
}

impl ProcessIdentity {
    pub fn from_env(service: impl Into<String>) -> Self {
        let service = service.into();
        let session_id = std::env::var("TRADING_SESSION_ID").unwrap_or_else(|_| new_id("session"));
        Self {
            service,
            session_id,
            run_id: new_id("run"),
        }
    }

    pub fn with_ids(
        service: impl Into<String>,
        session_id: impl Into<String>,
        run_id: impl Into<String>,
    ) -> Self {
        Self {
            service: service.into(),
            session_id: session_id.into(),
            run_id: run_id.into(),
        }
    }
}

pub fn current_process_identity() -> Option<ProcessIdentity> {
    CURRENT_PROCESS_IDENTITY
        .get()
        .and_then(|identity| identity.read().ok().and_then(|identity| identity.clone()))
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ModuleDescriptor {
    pub module: String,
    pub layer: ObservabilityLayer,
    pub version: String,
    pub kind: ModuleKind,
}

impl ModuleDescriptor {
    pub fn new(
        module: impl Into<String>,
        layer: ObservabilityLayer,
        version: impl Into<String>,
        kind: ModuleKind,
    ) -> Self {
        Self {
            module: module.into(),
            layer,
            version: version.into(),
            kind,
        }
    }
}

#[derive(Debug, Clone)]
pub struct ModuleContext {
    identity: ProcessIdentity,
    descriptor: ModuleDescriptor,
    symbol: Option<String>,
    window_id: Option<String>,
    event_id: Option<String>,
    dataset_id: Option<String>,
    model_id: Option<String>,
    protocol_version: Option<String>,
    build_sha: Option<String>,
}

impl ModuleContext {
    pub fn new(identity: ProcessIdentity, descriptor: ModuleDescriptor) -> Self {
        Self {
            identity,
            descriptor,
            symbol: None,
            window_id: None,
            event_id: None,
            dataset_id: None,
            model_id: None,
            protocol_version: None,
            build_sha: None,
        }
    }

    pub fn with_symbol(mut self, value: impl Into<String>) -> Self {
        self.symbol = Some(value.into());
        self
    }

    pub fn with_window_id(mut self, value: impl Into<String>) -> Self {
        self.window_id = Some(value.into());
        self
    }

    pub fn with_event_id(mut self, value: impl Into<String>) -> Self {
        self.event_id = Some(value.into());
        self
    }

    pub fn with_dataset_id(mut self, value: impl Into<String>) -> Self {
        self.dataset_id = Some(value.into());
        self
    }

    pub fn with_model_id(mut self, value: impl Into<String>) -> Self {
        self.model_id = Some(value.into());
        self
    }

    pub fn with_protocol_version(mut self, value: impl Into<String>) -> Self {
        self.protocol_version = Some(value.into());
        self
    }

    pub fn with_build_sha(mut self, value: impl Into<String>) -> Self {
        self.build_sha = Some(value.into());
        self
    }

    pub fn event(
        &self,
        level: tracing::Level,
        event_code: impl Into<String>,
        message: impl Into<String>,
    ) -> ObservabilityEvent {
        ObservabilityEvent {
            schema: OBSERVABILITY_EVENT_SCHEMA_V1.to_owned(),
            timestamp: Utc::now().to_rfc3339_opts(SecondsFormat::Millis, true),
            level: level.to_string(),
            event_code: event_code.into(),
            service: self.identity.service.clone(),
            module: self.descriptor.module.clone(),
            layer: self.descriptor.layer,
            module_version: self.descriptor.version.clone(),
            module_kind: self.descriptor.kind,
            session_id: self.identity.session_id.clone(),
            run_id: self.identity.run_id.clone(),
            pid: std::process::id(),
            message: redact_sensitive(&message.into()),
            symbol: self.symbol.clone(),
            window_id: self.window_id.clone(),
            event_id: self.event_id.clone(),
            dataset_id: self.dataset_id.clone(),
            model_id: self.model_id.clone(),
            protocol_version: self.protocol_version.clone(),
            build_sha: self.build_sha.clone(),
            fields: BTreeMap::new(),
        }
    }

    pub fn registered(&self) {
        self.emit(self.event(
            tracing::Level::INFO,
            "module.registered",
            "module registered",
        ));
    }

    pub fn started(&self) {
        self.emit(self.event(tracing::Level::INFO, "module.started", "module started"));
    }

    pub fn health(&self, state: HealthState, reason: impl AsRef<str>) {
        let code = match state {
            HealthState::Starting => "module.starting",
            HealthState::Healthy => "module.healthy",
            HealthState::Degraded => "module.degraded",
            HealthState::Recovering => "module.recovering",
            HealthState::Unavailable => "module.unavailable",
            HealthState::Stopped => "module.stopped",
        };
        let mut event = self.event(tracing::Level::INFO, code, reason.as_ref());
        event.fields.insert(
            "health_state".to_owned(),
            serde_json::to_value(state).unwrap_or(serde_json::Value::Null),
        );
        self.emit(event);
    }

    pub fn completed(&self, latency_ms: u64, message: impl AsRef<str>) {
        let mut event = self.event(tracing::Level::INFO, "compute.completed", message.as_ref());
        event
            .fields
            .insert("latency_ms".to_owned(), latency_ms.into());
        self.emit(event);
    }

    pub fn rejected(&self, reason_code: impl AsRef<str>, message: impl AsRef<str>) {
        let mut event = self.event(tracing::Level::WARN, "compute.rejected", message.as_ref());
        event.fields.insert(
            "rejection_reason".to_owned(),
            reason_code.as_ref().to_owned().into(),
        );
        self.emit(event);
    }

    pub fn error_event(
        &self,
        event_code: impl Into<String>,
        message: impl Into<String>,
        error: &anyhow::Error,
    ) -> ObservabilityEvent {
        let mut event = self.event(tracing::Level::ERROR, event_code, message);
        event
            .fields
            .insert("error_chain".to_owned(), format!("{error:#}").into());
        event.fields.insert(
            "error_causes".to_owned(),
            error
                .chain()
                .map(ToString::to_string)
                .collect::<Vec<_>>()
                .into(),
        );
        event
    }

    pub fn error(
        &self,
        event_code: impl Into<String>,
        message: impl Into<String>,
        error: &anyhow::Error,
    ) {
        self.emit(self.error_event(event_code, message, error));
    }

    pub fn stopped(&self) {
        self.health(HealthState::Stopped, "module stopped");
    }

    pub fn recovered(&self, message: impl AsRef<str>) {
        let mut event = self.event(tracing::Level::INFO, "module.recovered", message.as_ref());
        event.fields.insert(
            "health_state".to_owned(),
            serde_json::to_value(HealthState::Healthy).unwrap_or(serde_json::Value::Null),
        );
        self.emit(event);
    }

    pub fn emit(&self, event: ObservabilityEvent) {
        let fields = serde_json::to_string(&event.fields).unwrap_or_else(|_| "{}".to_owned());
        let payload = serde_json::to_string(&event).unwrap_or_else(|_| "{}".to_owned());
        match event.level.as_str() {
            "ERROR" => tracing::event!(
                tracing::Level::ERROR,
                schema = %event.schema, event_code = %event.event_code,
                service = %event.service, module = %event.module, obs_layer = ?event.layer,
                module_version = %event.module_version, module_kind = ?event.module_kind,
                session_id = %event.session_id, run_id = %event.run_id, pid = event.pid,
                message = %event.message, observability_fields = %fields,
                observability_payload = %payload
            ),
            "WARN" => tracing::event!(
                tracing::Level::WARN,
                schema = %event.schema, event_code = %event.event_code,
                service = %event.service, module = %event.module, obs_layer = ?event.layer,
                module_version = %event.module_version, module_kind = ?event.module_kind,
                session_id = %event.session_id, run_id = %event.run_id, pid = event.pid,
                message = %event.message, observability_fields = %fields,
                observability_payload = %payload
            ),
            "DEBUG" => tracing::event!(
                tracing::Level::DEBUG,
                schema = %event.schema, event_code = %event.event_code,
                service = %event.service, module = %event.module, obs_layer = ?event.layer,
                module_version = %event.module_version, module_kind = ?event.module_kind,
                session_id = %event.session_id, run_id = %event.run_id, pid = event.pid,
                message = %event.message, observability_fields = %fields,
                observability_payload = %payload
            ),
            "TRACE" => tracing::event!(
                tracing::Level::TRACE,
                schema = %event.schema, event_code = %event.event_code,
                service = %event.service, module = %event.module, obs_layer = ?event.layer,
                module_version = %event.module_version, module_kind = ?event.module_kind,
                session_id = %event.session_id, run_id = %event.run_id, pid = event.pid,
                message = %event.message, observability_fields = %fields,
                observability_payload = %payload
            ),
            _ => tracing::event!(
                tracing::Level::INFO,
                schema = %event.schema, event_code = %event.event_code,
                service = %event.service, module = %event.module, obs_layer = ?event.layer,
                module_version = %event.module_version, module_kind = ?event.module_kind,
                session_id = %event.session_id, run_id = %event.run_id, pid = event.pid,
                message = %event.message, observability_fields = %fields,
                observability_payload = %payload
            ),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ObservabilityEvent {
    pub schema: String,
    pub timestamp: String,
    pub level: String,
    pub event_code: String,
    pub service: String,
    pub module: String,
    pub layer: ObservabilityLayer,
    pub module_version: String,
    pub module_kind: ModuleKind,
    pub session_id: String,
    pub run_id: String,
    pub pid: u32,
    pub message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub symbol: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub window_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub event_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub dataset_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub protocol_version: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub build_sha: Option<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub fields: BTreeMap<String, serde_json::Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct ObservabilityHealthSnapshot {
    #[serde(default)]
    pub service: String,
    #[serde(default)]
    pub session_id: String,
    #[serde(default)]
    pub run_id: String,
    #[serde(default)]
    pub pid: u32,
    #[serde(default)]
    pub updated_at: String,
    #[serde(default)]
    pub writer_state: String,
    pub writer_healthy: bool,
    pub queue_capacity: usize,
    pub queued_events: u64,
    pub dropped_debug_trace: u64,
    #[serde(default)]
    pub dropped_critical: u64,
    pub last_error: Option<String>,
    pub disk_available_bytes: Option<u64>,
    #[serde(default)]
    pub rotated_archives: u64,
    #[serde(default)]
    pub last_rotation_at: Option<String>,
    #[serde(default)]
    pub last_archive_path: Option<String>,
    #[serde(default)]
    pub last_rotation_error: Option<String>,
}

#[derive(Debug, Clone)]
pub struct ObservabilityQuery {
    pub session_id: Option<String>,
    pub run_id: Option<String>,
    pub module: Option<String>,
    pub window_id: Option<String>,
    pub event_id: Option<String>,
    pub event_code: Option<String>,
    pub since: Option<String>,
    pub until: Option<String>,
    pub limit: usize,
}

impl ObservabilityQuery {
    fn matches_without_session(&self, event: &ObservabilityEvent) -> bool {
        let event_time = chrono::DateTime::parse_from_rfc3339(&event.timestamp).ok();
        option_matches(&self.run_id, &event.run_id)
            && option_matches(&self.module, &event.module)
            && option_matches_optional(&self.window_id, event.window_id.as_ref())
            && option_matches_optional(&self.event_id, event.event_id.as_ref())
            && option_matches(&self.event_code, &event.event_code)
            && self.since.as_ref().is_none_or(|since| {
                event_time.is_some_and(|event_time| {
                    chrono::DateTime::parse_from_rfc3339(since)
                        .is_ok_and(|since| event_time >= since)
                })
            })
            && self.until.as_ref().is_none_or(|until| {
                event_time.is_some_and(|event_time| {
                    chrono::DateTime::parse_from_rfc3339(until)
                        .is_ok_and(|until| event_time <= until)
                })
            })
    }

    pub fn apply(&self, events: Vec<ObservabilityEvent>) -> Vec<ObservabilityEvent> {
        let linked_sessions = self
            .session_id
            .as_deref()
            .map(|session_id| expand_linked_sessions(&events, [session_id.to_owned()].into()));
        let mut matching = events
            .into_iter()
            .filter(|event| {
                linked_sessions
                    .as_ref()
                    .is_none_or(|sessions| session_matches_set(sessions, event))
                    && self.matches_without_session(event)
            })
            .collect::<Vec<_>>();
        if matching.len() > self.limit {
            matching.drain(..matching.len() - self.limit);
        }
        matching
    }
}

impl Default for ObservabilityQuery {
    fn default() -> Self {
        Self {
            session_id: None,
            run_id: None,
            module: None,
            window_id: None,
            event_id: None,
            event_code: None,
            since: None,
            until: None,
            limit: 10_000,
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct ModuleHealthStatus {
    pub service: String,
    pub module: String,
    pub session_id: String,
    pub run_id: String,
    pub state: Option<String>,
    pub last_event_code: String,
    pub last_event_at: String,
    pub last_message: String,
    pub error_count: u64,
}

#[derive(Debug, Clone, Serialize)]
pub struct ObservabilityDoctorReport {
    pub healthy: bool,
    pub directory: PathBuf,
    pub directory_writable: bool,
    pub health_snapshot_readable: bool,
    pub writer_snapshots: usize,
    pub unhealthy_writers: usize,
    pub rotation_error_writers: usize,
    pub dropped_critical: u64,
    pub registered_modules: usize,
    pub active_files: usize,
    pub stale_active_files: Vec<PathBuf>,
    pub event_files: usize,
    pub gzip_files_checked: usize,
    pub corrupt_gzip_files: Vec<PathBuf>,
    pub incomplete_rotation_files: Vec<PathBuf>,
    pub missing_rotation_archives: Vec<PathBuf>,
}

pub trait AlertSink: Send + Sync {
    fn publish(&self, event: &ObservabilityEvent) -> Result<()>;
}

#[derive(Debug)]
pub struct ObservabilityFollower {
    directory: PathBuf,
    cursors: HashMap<PathBuf, FileCursor>,
    linked_sessions: HashSet<String>,
    root_session: Option<String>,
    unmatched_events: VecDeque<ObservabilityEvent>,
}

#[derive(Debug, Clone, Copy)]
struct FileCursor {
    identity: u128,
    offset: u64,
    modified: SystemTime,
    prefix_digest: [u8; 32],
}

impl ObservabilityFollower {
    pub fn new(directory: PathBuf) -> Self {
        Self {
            directory,
            cursors: HashMap::new(),
            linked_sessions: HashSet::new(),
            root_session: None,
            unmatched_events: VecDeque::new(),
        }
    }

    pub fn poll(&mut self, query: &ObservabilityQuery) -> Result<Vec<ObservabilityEvent>> {
        let mut paths = fs::read_dir(&self.directory)?
            .filter_map(|entry| entry.ok().map(|entry| entry.path()))
            .filter(|path| {
                let name = path
                    .file_name()
                    .and_then(|value| value.to_str())
                    .unwrap_or("");
                name.ends_with(".active.jsonl")
            })
            .collect::<Vec<_>>();
        paths.sort();
        let mut events = Vec::new();
        let mut pending_rotation_paths = HashSet::new();
        for (previous_path, cursor) in self.cursors.clone() {
            let unchanged = previous_path.metadata().is_ok_and(|metadata| {
                file_identity(&metadata) == cursor.identity
                    && metadata.len() >= cursor.offset
                    && file_prefix_digest(&previous_path, cursor.offset)
                        .is_ok_and(|digest| digest == cursor.prefix_digest)
            });
            if unchanged {
                continue;
            }
            let archives = finalized_archives_since(&previous_path, cursor.modified)?;
            if archives.is_empty() {
                // The writer may currently be between renaming the active file
                // and atomically publishing its gzip archive. Keep the cursor
                // so the unread tail can be recovered on a later poll. Do not
                // read a replacement active file at this path until that tail
                // is available, otherwise an inode reuse can skip its prefix.
                pending_rotation_paths.insert(previous_path);
                continue;
            }
            for (index, archive) in archives.into_iter().enumerate() {
                let mut decoder = GzDecoder::new(File::open(&archive)?);
                if index == 0 {
                    std::io::copy(
                        &mut std::io::Read::by_ref(&mut decoder).take(cursor.offset),
                        &mut std::io::sink(),
                    )?;
                }
                visit_jsonl(BufReader::new(decoder), &archive, &mut |event| {
                    events.push(event);
                    Ok(())
                })?;
            }
            self.cursors.remove(&previous_path);
        }
        for path in paths {
            if pending_rotation_paths.contains(&path) {
                continue;
            }
            let mut file = File::open(&path)?;
            let metadata = file.metadata()?;
            let identity = file_identity(&metadata);
            let offset = self
                .cursors
                .get(&path)
                .filter(|cursor| cursor.identity == identity && cursor.offset <= metadata.len())
                .map(|cursor| cursor.offset)
                .unwrap_or(0);
            file.seek(SeekFrom::Start(offset))?;
            let mut reader = BufReader::new(file);
            let mut consumed = offset;
            loop {
                let mut line = String::new();
                let bytes = reader.read_line(&mut line)?;
                if bytes == 0 {
                    break;
                }
                if !line.ends_with('\n') {
                    break;
                }
                consumed = consumed.saturating_add(bytes as u64);
                if !line.trim().is_empty() {
                    let event: ObservabilityEvent = serde_json::from_str(line.trim_end())
                        .with_context(|| {
                            format!("invalid observability JSON in {}", path.display())
                        })?;
                    anyhow::ensure!(
                        event.schema == OBSERVABILITY_EVENT_SCHEMA_V1,
                        "unsupported observability schema in {}",
                        path.display()
                    );
                    events.push(event);
                }
            }
            self.cursors.insert(
                path,
                FileCursor {
                    identity,
                    offset: consumed,
                    modified: metadata.modified().unwrap_or(UNIX_EPOCH),
                    prefix_digest: reader_prefix_digest(&mut reader, consumed)?,
                },
            );
        }
        events.sort_by(compare_event_timestamps);
        if self.root_session != query.session_id {
            self.root_session.clone_from(&query.session_id);
            self.linked_sessions.clear();
            self.unmatched_events.clear();
            if let Some(session_id) = query.session_id.as_ref() {
                self.linked_sessions.insert(session_id.clone());
            }
        }
        if query.session_id.is_some() {
            let mut candidates = self.unmatched_events.drain(..).collect::<Vec<_>>();
            candidates.extend(events);
            self.linked_sessions =
                expand_linked_sessions(&candidates, self.linked_sessions.clone());
            let mut matching = Vec::new();
            for event in candidates {
                if session_matches_set(&self.linked_sessions, &event)
                    && query.matches_without_session(&event)
                {
                    matching.push(event);
                } else {
                    self.unmatched_events.push_back(event);
                    if self.unmatched_events.len() > 10_000 {
                        self.unmatched_events.pop_front();
                    }
                }
            }
            let mut matching = matching.into_iter().collect::<Vec<_>>();
            if matching.len() > query.limit {
                matching.drain(..matching.len() - query.limit);
            }
            Ok(matching)
        } else {
            Ok(query.apply(events))
        }
    }
}

const FILE_CURSOR_PREFIX_BYTES: u64 = 512;

fn file_prefix_digest(path: &Path, consumed: u64) -> Result<[u8; 32]> {
    reader_prefix_digest(&mut File::open(path)?, consumed)
}

fn reader_prefix_digest(reader: &mut (impl Read + Seek), consumed: u64) -> Result<[u8; 32]> {
    let prefix_len = consumed.min(FILE_CURSOR_PREFIX_BYTES) as usize;
    reader.seek(SeekFrom::Start(0))?;
    let mut prefix = vec![0_u8; prefix_len];
    reader.read_exact(&mut prefix)?;
    Ok(Sha256::digest(prefix).into())
}

fn finalized_archives_since(
    active_path: &Path,
    active_modified: SystemTime,
) -> Result<Vec<PathBuf>> {
    let Some(parent) = active_path.parent() else {
        return Ok(Vec::new());
    };
    let stem = active_path
        .file_name()
        .and_then(|value| value.to_str())
        .unwrap_or("")
        .trim_end_matches(".active.jsonl");
    let mut candidates = fs::read_dir(parent)?
        .filter_map(|entry| entry.ok().map(|entry| entry.path()))
        .filter_map(|path| {
            let name = path.file_name()?.to_str()?;
            if !name.starts_with(&format!("{stem}.")) || !name.ends_with(".jsonl.gz") {
                return None;
            }
            let modified = path.metadata().ok()?.modified().ok()?;
            (modified >= active_modified).then_some((modified, path))
        })
        .collect::<Vec<_>>();
    candidates.sort_by_key(|(modified, _)| *modified);
    Ok(candidates.into_iter().map(|(_, path)| path).collect())
}

fn option_matches(filter: &Option<String>, value: &str) -> bool {
    filter.as_ref().is_none_or(|filter| filter == value)
}

fn compare_event_timestamps(
    left: &ObservabilityEvent,
    right: &ObservabilityEvent,
) -> std::cmp::Ordering {
    match (
        chrono::DateTime::parse_from_rfc3339(&left.timestamp),
        chrono::DateTime::parse_from_rfc3339(&right.timestamp),
    ) {
        (Ok(left), Ok(right)) => left.cmp(&right),
        _ => left.timestamp.cmp(&right.timestamp),
    }
}

fn session_matches_set(sessions: &HashSet<String>, event: &ObservabilityEvent) -> bool {
    sessions.contains(&event.session_id)
        || event
            .fields
            .get("request_session_id")
            .and_then(|value| value.as_str())
            .is_some_and(|request_session_id| sessions.contains(request_session_id))
}

fn expand_linked_sessions(
    events: &[ObservabilityEvent],
    mut sessions: HashSet<String>,
) -> HashSet<String> {
    loop {
        let mut discovered = Vec::new();
        for event in events {
            if sessions.contains(&event.session_id) {
                discovered.extend(
                    ["source_session_id", "correlation_session_id"]
                        .into_iter()
                        .filter_map(|field| {
                            event.fields.get(field).and_then(|value| value.as_str())
                        })
                        .filter(|value| !value.is_empty())
                        .map(ToOwned::to_owned),
                );
            }
            if event
                .fields
                .get("request_session_id")
                .and_then(|value| value.as_str())
                .is_some_and(|request_session_id| sessions.contains(request_session_id))
            {
                discovered.push(event.session_id.clone());
            }
        }
        let previous_len = sessions.len();
        sessions.extend(discovered);
        if sessions.len() == previous_len {
            return sessions;
        }
    }
}

fn linked_sessions_from_directory(directory: &Path, root: &str) -> Result<HashSet<String>> {
    let mut edges = HashMap::<String, HashSet<String>>::new();
    visit_events(directory, |event| {
        let sources = edges.entry(event.session_id.clone()).or_default();
        for field in ["source_session_id", "correlation_session_id"] {
            if let Some(source) = event.fields.get(field).and_then(|value| value.as_str())
                && !source.is_empty()
            {
                sources.insert(source.to_owned());
            }
        }
        if let Some(request_session_id) = event
            .fields
            .get("request_session_id")
            .and_then(|value| value.as_str())
            .filter(|value| !value.is_empty())
        {
            edges
                .entry(request_session_id.to_owned())
                .or_default()
                .insert(event.session_id);
        }
        Ok(())
    })?;
    let mut linked = HashSet::from([root.to_owned()]);
    let mut pending = vec![root.to_owned()];
    while let Some(session_id) = pending.pop() {
        if let Some(sources) = edges.get(&session_id) {
            for source in sources {
                if linked.insert(source.clone()) {
                    pending.push(source.clone());
                }
            }
        }
    }
    Ok(linked)
}

fn option_matches_optional(filter: &Option<String>, value: Option<&String>) -> bool {
    filter
        .as_ref()
        .is_none_or(|filter| value.is_some_and(|value| filter == value))
}

#[derive(Debug)]
enum WriterMessage {
    Event(ObservabilityEvent),
}

#[derive(Debug, Default)]
struct WriterHealth {
    running: AtomicBool,
    queued_events: AtomicU64,
    dropped_debug_trace: AtomicU64,
    dropped_critical: AtomicU64,
    last_error: Mutex<Option<String>>,
    rotated_archives: AtomicU64,
    last_rotation_at: Mutex<Option<String>>,
    last_archive_path: Mutex<Option<String>>,
    last_rotation_error: Mutex<Option<String>>,
}

#[derive(Debug, Default)]
struct EventPolicyState {
    last_debug: HashMap<String, SystemTime>,
    duplicate_errors: HashMap<String, DuplicateError>,
}

#[derive(Debug)]
struct DuplicateError {
    first_seen: SystemTime,
    suppressed: u64,
}

#[derive(Debug)]
struct UnifiedObservabilityLayer {
    sender: SyncSender<WriterMessage>,
    health: Arc<WriterHealth>,
    identity: ProcessIdentity,
    settings: ObservabilitySettings,
    trace_modules: HashSet<String>,
    trace_deadline: SystemTime,
    policy: Mutex<EventPolicyState>,
    descriptors: Arc<RwLock<HashMap<String, ModuleDescriptor>>>,
}

impl<S> SubscriberLayer<S> for UnifiedObservabilityLayer
where
    S: Subscriber + for<'lookup> LookupSpan<'lookup>,
{
    fn enabled(&self, metadata: &tracing::Metadata<'_>, _context: LayerContext<'_, S>) -> bool {
        match *metadata.level() {
            tracing::Level::DEBUG => self.settings.debug_enabled,
            tracing::Level::TRACE => {
                !self.trace_modules.is_empty() && SystemTime::now() <= self.trace_deadline
            }
            _ => true,
        }
    }

    fn on_event(&self, event: &Event<'_>, _context: LayerContext<'_, S>) {
        let level = *event.metadata().level();
        // A per-layer EnvFilter can admit typed events through the lifecycle
        // directive even when this layer's enabled hook rejected DEBUG. Enforce
        // the operator switch before normalization/serialization as well.
        if level == tracing::Level::DEBUG && !self.settings.debug_enabled {
            return;
        }
        let mut visitor = JsonVisitor::default();
        event.record(&mut visitor);
        let mut normalized =
            normalize_tracing_event(event, visitor.fields, &self.identity, &self.descriptors);
        if level == tracing::Level::TRACE
            && (SystemTime::now() > self.trace_deadline
                || (!self.trace_modules.contains(&normalized.module)
                    && !self.trace_modules.contains(event.metadata().target())
                    && !self.trace_modules.contains("*")))
        {
            return;
        }
        normalized.message = redact_sensitive(&normalized.message);
        redact_fields(&mut normalized.fields);
        if !self.should_emit(&mut normalized) {
            return;
        }
        enqueue_event(&self.sender, &self.health, normalized);
    }
}

impl UnifiedObservabilityLayer {
    fn should_emit(&self, event: &mut ObservabilityEvent) -> bool {
        let now = SystemTime::now();
        let mut policy = match self.policy.try_lock() {
            Ok(policy) => policy,
            Err(_) if matches!(event.level.as_str(), "DEBUG" | "TRACE") => {
                self.health
                    .dropped_debug_trace
                    .fetch_add(1, Ordering::Relaxed);
                return false;
            }
            // Lifecycle and fault events must remain visible. If aggregation is
            // briefly contended, emit them without deduplication rather than
            // waiting on a market-data thread.
            Err(_) => return true,
        };
        if event.level == "DEBUG" {
            let key = format!(
                "{}:{}:{}:{}",
                event.module,
                event.event_code,
                event.symbol.as_deref().unwrap_or(""),
                event.session_id
            );
            if policy.last_debug.get(&key).is_some_and(|last| {
                now.duration_since(*last).unwrap_or_default() < self.settings.debug_sample_interval
            }) {
                self.health
                    .dropped_debug_trace
                    .fetch_add(1, Ordering::Relaxed);
                return false;
            }
            policy.last_debug.insert(key, now);
        }
        if matches!(event.level.as_str(), "WARN" | "ERROR") {
            prune_duplicate_errors(
                &mut policy.duplicate_errors,
                now,
                self.settings.duplicate_error_window,
            );
            let key = format!("{}:{}:{}", event.module, event.event_code, event.message);
            if let Some(existing) = policy.duplicate_errors.get_mut(&key) {
                if now.duration_since(existing.first_seen).unwrap_or_default()
                    < self.settings.duplicate_error_window
                {
                    existing.suppressed = existing.suppressed.saturating_add(1);
                    return false;
                }
                if existing.suppressed > 0 {
                    event.fields.insert(
                        "original_event_code".to_owned(),
                        event.event_code.clone().into(),
                    );
                    event
                        .fields
                        .insert("suppressed_count".to_owned(), existing.suppressed.into());
                    event.event_code = "observability.error_summary".to_owned();
                    event.message = format!(
                        "{} repeated errors suppressed in the previous aggregation window",
                        existing.suppressed
                    );
                }
            }
            policy.duplicate_errors.insert(
                key,
                DuplicateError {
                    first_seen: now,
                    suppressed: 0,
                },
            );
        }
        if event.event_code.ends_with(".recovered") {
            let module_prefix = format!("{}:", event.module);
            let suppressed = policy
                .duplicate_errors
                .iter()
                .filter(|(key, _)| key.starts_with(&module_prefix))
                .map(|(_, error)| error.suppressed)
                .sum::<u64>();
            if suppressed > 0 {
                event
                    .fields
                    .insert("suppressed_error_count".to_owned(), suppressed.into());
            }
            policy
                .duplicate_errors
                .retain(|key, _| !key.starts_with(&module_prefix));
        }
        true
    }
}

fn prune_duplicate_errors(
    errors: &mut HashMap<String, DuplicateError>,
    now: SystemTime,
    aggregation_window: Duration,
) {
    let retention = aggregation_window.saturating_mul(2);
    errors.retain(|_, error| now.duration_since(error.first_seen).unwrap_or_default() < retention);
    if errors.len() < MAX_DUPLICATE_ERROR_KEYS {
        return;
    }
    let mut oldest = errors
        .iter()
        .map(|(key, error)| (error.first_seen, key.clone()))
        .collect::<Vec<_>>();
    oldest.sort_by_key(|(first_seen, _)| *first_seen);
    let remove_count = errors.len() - (MAX_DUPLICATE_ERROR_KEYS - 1);
    for (_, key) in oldest.into_iter().take(remove_count) {
        errors.remove(&key);
    }
}

#[derive(Default)]
struct JsonVisitor {
    fields: BTreeMap<String, serde_json::Value>,
}

impl Visit for JsonVisitor {
    fn record_bool(&mut self, field: &tracing::field::Field, value: bool) {
        self.fields.insert(field.name().to_owned(), value.into());
    }

    fn record_i64(&mut self, field: &tracing::field::Field, value: i64) {
        self.fields.insert(field.name().to_owned(), value.into());
    }

    fn record_u64(&mut self, field: &tracing::field::Field, value: u64) {
        self.fields.insert(field.name().to_owned(), value.into());
    }

    fn record_f64(&mut self, field: &tracing::field::Field, value: f64) {
        self.fields.insert(field.name().to_owned(), value.into());
    }

    fn record_str(&mut self, field: &tracing::field::Field, value: &str) {
        self.fields.insert(field.name().to_owned(), value.into());
    }

    fn record_debug(&mut self, field: &tracing::field::Field, value: &dyn std::fmt::Debug) {
        self.fields
            .insert(field.name().to_owned(), format!("{value:?}").into());
    }
}

fn normalize_tracing_event(
    event: &Event<'_>,
    mut fields: BTreeMap<String, serde_json::Value>,
    identity: &ProcessIdentity,
    descriptors: &RwLock<HashMap<String, ModuleDescriptor>>,
) -> ObservabilityEvent {
    if let Some(payload) = fields
        .remove("observability_payload")
        .and_then(|value| value.as_str().map(ToOwned::to_owned))
        && let Ok(event) = serde_json::from_str::<ObservabilityEvent>(&payload)
    {
        return event;
    }
    let message =
        take_string(&mut fields, "message").unwrap_or_else(|| event.metadata().name().to_owned());
    let event_code =
        take_string(&mut fields, "event_code").unwrap_or_else(|| "log.message".to_owned());
    let module =
        take_string(&mut fields, "module").unwrap_or_else(|| event.metadata().target().to_owned());
    let descriptor = descriptors
        .read()
        .ok()
        .and_then(|descriptors| descriptors.get(&module).cloned());
    let layer = take_string(&mut fields, "obs_layer")
        .and_then(|value| serde_json::from_str(&format!("\"{}\"", value.to_ascii_lowercase())).ok())
        .or_else(|| descriptor.as_ref().map(|descriptor| descriptor.layer))
        .unwrap_or(ObservabilityLayer::Runtime);
    let module_kind = take_string(&mut fields, "module_kind")
        .and_then(|value| serde_json::from_str(&format!("\"{}\"", value.to_ascii_lowercase())).ok())
        .or_else(|| descriptor.as_ref().map(|descriptor| descriptor.kind))
        .unwrap_or(ModuleKind::Runtime);
    let pid = fields
        .remove("pid")
        .and_then(|value| value.as_u64())
        .unwrap_or_else(|| u64::from(std::process::id())) as u32;
    let request_session_id =
        take_string(&mut fields, "request_session_id").filter(|value| !value.trim().is_empty());
    if let Some(extra) = fields
        .remove("observability_fields")
        .and_then(|value| value.as_str().map(ToOwned::to_owned))
        .and_then(|value| serde_json::from_str::<BTreeMap<String, serde_json::Value>>(&value).ok())
    {
        fields.extend(extra);
    }
    fields.remove("schema");
    ObservabilityEvent {
        schema: OBSERVABILITY_EVENT_SCHEMA_V1.to_owned(),
        timestamp: Utc::now().to_rfc3339_opts(SecondsFormat::Millis, true),
        level: event.metadata().level().to_string(),
        event_code,
        service: take_string(&mut fields, "service").unwrap_or_else(|| identity.service.clone()),
        module,
        layer,
        module_version: take_string(&mut fields, "module_version")
            .or_else(|| {
                descriptor
                    .as_ref()
                    .map(|descriptor| descriptor.version.clone())
            })
            .unwrap_or_else(|| "unregistered".to_owned()),
        module_kind,
        session_id: request_session_id
            .or_else(|| take_string(&mut fields, "session_id"))
            .unwrap_or_else(|| identity.session_id.clone()),
        run_id: take_string(&mut fields, "run_id").unwrap_or_else(|| identity.run_id.clone()),
        pid,
        message,
        symbol: take_string(&mut fields, "symbol"),
        window_id: take_string(&mut fields, "window_id"),
        event_id: take_string(&mut fields, "event_id"),
        dataset_id: take_string(&mut fields, "dataset_id"),
        model_id: take_string(&mut fields, "model_id"),
        protocol_version: take_string(&mut fields, "protocol_version"),
        build_sha: take_string(&mut fields, "build_sha"),
        fields,
    }
}

fn take_string(fields: &mut BTreeMap<String, serde_json::Value>, name: &str) -> Option<String> {
    fields.remove(name).and_then(|value| match value {
        serde_json::Value::String(value) => Some(value.trim_matches('"').to_owned()),
        serde_json::Value::Null => None,
        value => Some(value.to_string()),
    })
}

fn emit_terminal(event: &ObservabilityEvent) {
    let is_state_change = event.event_code.starts_with("module.")
        || event.event_code.ends_with(".recovered")
        || event.event_code.ends_with(".degraded")
        || event.event_code.ends_with(".unavailable");
    if is_state_change || matches!(event.level.as_str(), "WARN" | "ERROR") {
        eprintln!(
            "[{}] {} · {} · {}",
            event.level, event.module, event.event_code, event.message
        );
    }
}

fn enqueue_event(
    sender: &SyncSender<WriterMessage>,
    health: &WriterHealth,
    event: ObservabilityEvent,
) {
    health.queued_events.fetch_add(1, Ordering::Relaxed);
    match sender.try_send(WriterMessage::Event(event)) {
        Ok(()) => {}
        Err(TrySendError::Full(WriterMessage::Event(event))) => {
            if matches!(event.level.as_str(), "DEBUG" | "TRACE") {
                health.queued_events.fetch_sub(1, Ordering::Relaxed);
                health.dropped_debug_trace.fetch_add(1, Ordering::Relaxed);
            } else {
                health.queued_events.fetch_sub(1, Ordering::Relaxed);
                health.dropped_critical.fetch_add(1, Ordering::Relaxed);
                if event.level == "ERROR" {
                    eprintln!(
                        "[observability-fallback] {}: {}",
                        event.event_code, event.message
                    );
                }
            }
        }
        Err(TrySendError::Disconnected(WriterMessage::Event(event))) => {
            health.queued_events.fetch_sub(1, Ordering::Relaxed);
            health.dropped_critical.fetch_add(1, Ordering::Relaxed);
            if event.level == "ERROR" {
                eprintln!(
                    "[observability-fallback] {}: {}",
                    event.event_code, event.message
                );
            }
        }
    }
}

#[derive(Debug)]
pub struct ObservabilityGuard {
    sender: SyncSender<WriterMessage>,
    worker: Option<JoinHandle<()>>,
    health: Arc<WriterHealth>,
    settings: ObservabilitySettings,
    identity: ProcessIdentity,
    stop: Arc<AtomicBool>,
    done: mpsc::Receiver<()>,
    descriptors: Arc<RwLock<HashMap<String, ModuleDescriptor>>>,
}

impl ObservabilityGuard {
    pub fn module(&self, descriptor: ModuleDescriptor) -> ObservedModule {
        if let Ok(mut descriptors) = self.descriptors.write() {
            descriptors.insert(descriptor.module.clone(), descriptor.clone());
        }
        let context = ModuleContext::new(self.identity.clone(), descriptor);
        context.registered();
        context.started();
        ObservedModule { context }
    }

    pub fn record(&self, mut event: ObservabilityEvent) -> Result<()> {
        event.schema = OBSERVABILITY_EVENT_SCHEMA_V1.to_owned();
        event.message = redact_sensitive(&event.message);
        redact_fields(&mut event.fields);
        self.health.queued_events.fetch_add(1, Ordering::Relaxed);
        match self.sender.try_send(WriterMessage::Event(event)) {
            Ok(()) => Ok(()),
            Err(TrySendError::Full(WriterMessage::Event(event))) => {
                if event.level == tracing::Level::DEBUG.as_str()
                    || event.level == tracing::Level::TRACE.as_str()
                {
                    self.health.queued_events.fetch_sub(1, Ordering::Relaxed);
                    self.health
                        .dropped_debug_trace
                        .fetch_add(1, Ordering::Relaxed);
                    Err(anyhow!("observability queue is full"))
                } else {
                    self.health.queued_events.fetch_sub(1, Ordering::Relaxed);
                    self.health.dropped_critical.fetch_add(1, Ordering::Relaxed);
                    if event.level == tracing::Level::ERROR.as_str() {
                        eprintln!(
                            "[observability-fallback] {}: {}",
                            event.event_code, event.message
                        );
                    }
                    Err(anyhow!("observability writer is unavailable"))
                }
            }
            Err(TrySendError::Disconnected(WriterMessage::Event(event))) => {
                self.health.queued_events.fetch_sub(1, Ordering::Relaxed);
                self.health.dropped_critical.fetch_add(1, Ordering::Relaxed);
                if event.level == tracing::Level::ERROR.as_str() {
                    eprintln!(
                        "[observability-fallback] {}: {}",
                        event.event_code, event.message
                    );
                }
                Err(anyhow!("observability writer is unavailable"))
            }
        }
    }

    pub fn health_snapshot(&self) -> ObservabilityHealthSnapshot {
        ObservabilityHealthSnapshot {
            service: self.identity.service.clone(),
            session_id: self.identity.session_id.clone(),
            run_id: self.identity.run_id.clone(),
            pid: std::process::id(),
            updated_at: Utc::now().to_rfc3339_opts(SecondsFormat::Millis, true),
            writer_state: "RUNNING".to_owned(),
            writer_healthy: self.health.running.load(Ordering::Relaxed),
            queue_capacity: self.settings.queue_capacity,
            queued_events: self.health.queued_events.load(Ordering::Relaxed),
            dropped_debug_trace: self.health.dropped_debug_trace.load(Ordering::Relaxed),
            dropped_critical: self.health.dropped_critical.load(Ordering::Relaxed),
            last_error: self
                .health
                .last_error
                .lock()
                .ok()
                .and_then(|value| value.clone()),
            disk_available_bytes: available_bytes(&self.settings.directory),
            rotated_archives: self.health.rotated_archives.load(Ordering::Relaxed),
            last_rotation_at: self
                .health
                .last_rotation_at
                .lock()
                .ok()
                .and_then(|value| value.clone()),
            last_archive_path: self
                .health
                .last_archive_path
                .lock()
                .ok()
                .and_then(|value| value.clone()),
            last_rotation_error: self
                .health
                .last_rotation_error
                .lock()
                .ok()
                .and_then(|value| value.clone()),
        }
    }
}

#[derive(Debug)]
pub struct ObservedModule {
    context: ModuleContext,
}

impl Deref for ObservedModule {
    type Target = ModuleContext;

    fn deref(&self) -> &Self::Target {
        &self.context
    }
}

impl Drop for ObservedModule {
    fn drop(&mut self) {
        self.context.stopped();
    }
}

impl Drop for ObservabilityGuard {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if self.done.recv_timeout(Duration::from_secs(3)).is_ok()
            && let Some(worker) = self.worker.take()
        {
            let _ = worker.join();
        }
    }
}

pub fn init_observability(
    settings: ObservabilitySettings,
    identity: ProcessIdentity,
) -> Result<ObservabilityGuard> {
    fs::create_dir_all(&settings.directory).with_context(|| {
        format!(
            "failed to create observability directory {}",
            settings.directory.display()
        )
    })?;
    recover_incomplete_rotations(&settings.directory, Duration::from_secs(30))?;
    let (sender, receiver) = mpsc::sync_channel(settings.queue_capacity.max(1));
    let health = Arc::new(WriterHealth::default());
    health.running.store(true, Ordering::Relaxed);
    let stop = Arc::new(AtomicBool::new(false));
    let worker_stop = Arc::clone(&stop);
    let (done_tx, done) = mpsc::channel();
    let worker_health = Arc::clone(&health);
    let worker_settings = settings.clone();
    let worker_identity = identity.clone();
    let guard_identity = identity.clone();
    let worker = std::thread::Builder::new()
        .name(format!("observability-{}", identity.service))
        .spawn(move || {
            let result = writer_loop(
                receiver,
                &worker_settings,
                &worker_identity,
                &worker_health,
                &worker_stop,
            );
            worker_health.running.store(false, Ordering::Release);
            if let Err(error) = result {
                let rendered = format!("{error:#}");
                if let Ok(mut last_error) = worker_health.last_error.lock() {
                    *last_error = Some(rendered.clone());
                }
                eprintln!("[observability-fallback] writer failed: {rendered}");
                let _ = write_health_snapshot(
                    &worker_settings,
                    &worker_identity,
                    &worker_health,
                    "FAILED",
                );
            }
            let _ = done_tx.send(());
        })
        .context("failed to start observability writer")?;

    let trace_modules = std::env::var("TRADING_TRACE_MODULES")
        .unwrap_or_default()
        .split(',')
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(ToOwned::to_owned)
        .collect::<HashSet<_>>();
    let descriptors = Arc::new(RwLock::new(HashMap::new()));
    let requested_trace_duration = std::env::var("TRADING_TRACE_DURATION_SECS")
        .ok()
        .and_then(|value| value.parse::<u64>().ok())
        .map(Duration::from_secs)
        .unwrap_or_default()
        .min(settings.trace_max_duration);
    let workspace_level = if !trace_modules.is_empty() {
        "trace"
    } else if settings.debug_enabled {
        "debug"
    } else {
        "info"
    };
    let default_filter = format!(
        "info,trading_system={workspace_level},trading_infra={workspace_level},trading_runtime={workspace_level},trading_research={workspace_level}"
    );
    let filter = EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| EnvFilter::new(default_filter))
        // Typed lifecycle events must not disappear when an operator narrows
        // RUST_LOG; TRACE is still constrained by the module/deadline policy.
        .add_directive("trading_infra::observability=trace".parse()?);
    let layer = UnifiedObservabilityLayer {
        sender: sender.clone(),
        health: Arc::clone(&health),
        identity,
        settings: settings.clone(),
        trace_modules,
        trace_deadline: SystemTime::now() + requested_trace_duration,
        policy: Mutex::new(EventPolicyState::default()),
        descriptors: Arc::clone(&descriptors),
    };
    tracing_subscriber::registry()
        .with(layer.with_filter(filter))
        .try_init()
        .context("failed to install the unified tracing subscriber")?;
    if let Ok(mut current) = CURRENT_PROCESS_IDENTITY
        .get_or_init(|| RwLock::new(None))
        .write()
    {
        *current = Some(guard_identity.clone());
    }

    Ok(ObservabilityGuard {
        sender,
        worker: Some(worker),
        health,
        settings,
        identity: guard_identity,
        stop,
        done,
        descriptors,
    })
}

pub fn init_process_observability(service: impl Into<String>) -> Result<ObservabilityGuard> {
    init_process_observability_with_settings(service, |_| {})
}

/// Apply process-specific presentation settings after the standard environment
/// settings, without changing the process environment or disabling durable Trace.
pub fn init_process_observability_with_settings(
    service: impl Into<String>,
    configure: impl FnOnce(&mut ObservabilitySettings),
) -> Result<ObservabilityGuard> {
    let mut settings = ObservabilitySettings::default();
    settings.directory = std::env::var_os("TRADING_OBSERVABILITY_DIR")
        .map(PathBuf::from)
        .or_else(|| {
            std::env::var_os("TRADING_RUNTIME_ROOT")
                .map(PathBuf::from)
                .map(|root| root.join("logs/observability"))
        })
        .unwrap_or(settings.directory);
    if std::env::var("TRADING_OBSERVABILITY_DEBUG").as_deref() == Ok("0") {
        settings.debug_enabled = false;
    }
    if std::env::var("TRADING_OBSERVABILITY_TERMINAL").as_deref() == Ok("0") {
        settings.terminal_enabled = false;
    }
    configure(&mut settings);
    init_observability(settings, ProcessIdentity::from_env(service))
}

fn writer_loop(
    receiver: mpsc::Receiver<WriterMessage>,
    settings: &ObservabilitySettings,
    identity: &ProcessIdentity,
    health: &WriterHealth,
    stop: &AtomicBool,
) -> Result<()> {
    let active_path = settings.directory.join(format!(
        "{}.{}.active.jsonl",
        safe_component(&identity.service),
        safe_component(&identity.run_id)
    ));
    let file = OpenOptions::new()
        .create(true)
        .append(true)
        .open(&active_path)
        .with_context(|| format!("failed to open {}", active_path.display()))?;
    let mut writer = BufWriter::new(file);
    let mut health_snapshot_failed =
        if let Err(error) = write_health_snapshot(settings, identity, health, "RUNNING") {
            let rendered = format!("HEALTH_SNAPSHOT: {error:#}");
            if let Ok(mut last_error) = health.last_error.lock() {
                *last_error = Some(rendered.clone());
            }
            eprintln!("[observability-fallback] {rendered}");
            true
        } else {
            false
        };
    let mut current_hour = Utc::now().format("%Y%m%dT%H").to_string();
    let mut last_health_write = SystemTime::now();
    let mut disk_degraded = available_bytes(&settings.directory)
        .is_some_and(|available| available < settings.minimum_free_bytes);
    loop {
        if last_health_write.elapsed().unwrap_or_default() >= Duration::from_secs(1) {
            disk_degraded = available_bytes(&settings.directory)
                .is_some_and(|available| available < settings.minimum_free_bytes);
            if !disk_degraded
                && let Ok(mut last_error) = health.last_error.lock()
                && last_error
                    .as_deref()
                    .is_some_and(|error| error.starts_with("LOW_DISK:"))
            {
                *last_error = None;
            }
            match write_health_snapshot(settings, identity, health, "RUNNING") {
                Ok(()) => {
                    health_snapshot_failed = false;
                    if let Ok(mut last_error) = health.last_error.lock()
                        && last_error
                            .as_deref()
                            .is_some_and(|error| error.starts_with("HEALTH_SNAPSHOT:"))
                    {
                        *last_error = None;
                    }
                }
                Err(error) => {
                    let rendered = format!("HEALTH_SNAPSHOT: {error:#}");
                    if let Ok(mut last_error) = health.last_error.lock() {
                        *last_error = Some(rendered.clone());
                    }
                    if !health_snapshot_failed {
                        eprintln!("[observability-fallback] {rendered}");
                    }
                    health_snapshot_failed = true;
                }
            }
            last_health_write = SystemTime::now();
        }
        let message = match receiver.recv_timeout(Duration::from_millis(50)) {
            Ok(message) => message,
            Err(RecvTimeoutError::Timeout) if stop.load(Ordering::Acquire) => break,
            Err(RecvTimeoutError::Timeout) => continue,
            Err(RecvTimeoutError::Disconnected) => break,
        };
        match message {
            WriterMessage::Event(event) => {
                if settings.terminal_enabled {
                    emit_terminal(&event);
                }
                if matches!(event.level.as_str(), "DEBUG" | "TRACE") && disk_degraded {
                    health.queued_events.fetch_sub(1, Ordering::Relaxed);
                    health.dropped_debug_trace.fetch_add(1, Ordering::Relaxed);
                    if let Ok(mut last_error) = health.last_error.lock() {
                        *last_error = Some("LOW_DISK: debug/trace persistence degraded".to_owned());
                    }
                    continue;
                }
                let normalized_hour = chrono::DateTime::parse_from_rfc3339(&event.timestamp)
                    .map(|timestamp| timestamp.format("%Y%m%dT%H").to_string())
                    .unwrap_or_else(|_| current_hour.clone());
                if normalized_hour != current_hour && !normalized_hour.is_empty() {
                    writer.flush()?;
                    drop(writer);
                    finalize_and_record_rotation(&active_path, &current_hour, health)?;
                    enforce_retention(settings)?;
                    current_hour = normalized_hour;
                    writer = BufWriter::new(
                        OpenOptions::new()
                            .create(true)
                            .append(true)
                            .open(&active_path)?,
                    );
                }
                let write_result = (|| -> Result<()> {
                    serde_json::to_writer(&mut writer, &event)?;
                    writer.write_all(b"\n")?;
                    writer.flush()?;
                    Ok(())
                })();
                health.queued_events.fetch_sub(1, Ordering::Relaxed);
                if let Err(error) = write_result {
                    if event.level == "ERROR" {
                        eprintln!(
                            "[observability-fallback] {}: {} · writer_error={error:#}",
                            event.event_code, event.message
                        );
                    }
                    return Err(error);
                }
            }
        }
    }
    drop(writer);
    if active_path
        .metadata()
        .is_ok_and(|metadata| metadata.len() > 0)
    {
        finalize_and_record_rotation(&active_path, &current_hour, health)?;
    }
    enforce_retention(settings)?;
    write_health_snapshot(settings, identity, health, "STOPPED")?;
    Ok(())
}

fn finalize_and_record_rotation(
    active_path: &Path,
    hour: &str,
    health: &WriterHealth,
) -> Result<()> {
    match finalize_active_file(active_path, hour) {
        Ok(Some(archive_path)) => {
            health.rotated_archives.fetch_add(1, Ordering::Relaxed);
            if let Ok(mut value) = health.last_rotation_at.lock() {
                *value = Some(Utc::now().to_rfc3339_opts(SecondsFormat::Millis, true));
            }
            if let Ok(mut value) = health.last_archive_path.lock() {
                *value = archive_path
                    .file_name()
                    .and_then(|name| name.to_str())
                    .map(ToOwned::to_owned);
            }
            if let Ok(mut value) = health.last_rotation_error.lock() {
                *value = None;
            }
            Ok(())
        }
        Ok(None) => Ok(()),
        Err(error) => {
            if let Ok(mut value) = health.last_rotation_error.lock() {
                *value = Some(format!("{error:#}"));
            }
            Err(error)
        }
    }
}

fn finalize_active_file(active_path: &Path, hour: &str) -> Result<Option<PathBuf>> {
    if !active_path.exists() {
        return Ok(None);
    }
    let directory = active_path
        .parent()
        .context("observability active file has no parent directory")?;
    let _rotation_lock = RotationLock::acquire(directory, false)?
        .context("blocking observability rotation lock was not acquired")?;
    let stem = active_path
        .file_name()
        .and_then(|value| value.to_str())
        .unwrap_or("observability.active.jsonl")
        .trim_end_matches(".active.jsonl");
    let final_path = active_path.with_file_name(format!("{stem}.{hour}.jsonl"));
    let final_path = if final_path.exists() {
        active_path.with_file_name(format!(
            "{stem}.{hour}.{}.jsonl",
            Utc::now().timestamp_millis()
        ))
    } else {
        final_path
    };
    let finalizing_path = final_path.with_extension("jsonl.finalizing");
    fs::rename(active_path, &finalizing_path)?;
    publish_finalizing_file(&finalizing_path, &final_path).map(Some)
}

fn publish_finalizing_file(finalizing_path: &Path, final_path: &Path) -> Result<PathBuf> {
    let gzip_path = final_path.with_extension("jsonl.gz");
    let temporary_gzip_path = final_path.with_extension("jsonl.gz.tmp");
    let mut source = File::open(&finalizing_path)?;
    let target = File::create(&temporary_gzip_path)?;
    let mut encoder = GzEncoder::new(target, Compression::fast());
    std::io::copy(&mut source, &mut encoder)?;
    encoder.finish()?.sync_all()?;
    verify_gzip(&temporary_gzip_path)?;
    fs::rename(temporary_gzip_path, &gzip_path)?;
    fs::remove_file(finalizing_path)?;
    Ok(gzip_path)
}

fn recover_incomplete_rotations(directory: &Path, minimum_age: Duration) -> Result<()> {
    let Some(_rotation_lock) = RotationLock::acquire(directory, true)? else {
        // Another live writer or recovery pass owns every rotation artifact
        // while the advisory lock is held. A later process startup can retry.
        return Ok(());
    };
    let running = read_health_snapshots(directory)
        .unwrap_or_default()
        .into_iter()
        // A writer can spend longer than the heartbeat threshold compressing
        // a large archive. PID liveness, not heartbeat freshness, owns its
        // finalizing artifact until the process exits.
        .filter(|snapshot| process_is_alive(snapshot.pid))
        .map(|snapshot| {
            format!(
                "{}.{}.",
                safe_component(&snapshot.service),
                safe_component(&snapshot.run_id)
            )
        })
        .collect::<Vec<_>>();
    let mut finalizing_files = fs::read_dir(directory)?
        .filter_map(|entry| entry.ok().map(|entry| entry.path()))
        .filter(|path| {
            path.file_name()
                .and_then(|value| value.to_str())
                .is_some_and(|name| name.ends_with(".jsonl.finalizing"))
        })
        .collect::<Vec<_>>();
    finalizing_files.sort();
    for finalizing_path in finalizing_files {
        if finalizing_path
            .metadata()
            .ok()
            .and_then(|metadata| metadata.modified().ok())
            .and_then(|modified| modified.elapsed().ok())
            .is_some_and(|age| age < minimum_age)
        {
            continue;
        }
        let name = finalizing_path
            .file_name()
            .and_then(|value| value.to_str())
            .unwrap_or("");
        if running.iter().any(|prefix| name.starts_with(prefix)) {
            continue;
        }
        let final_path = finalizing_path.with_extension("");
        let gzip_path = final_path.with_extension("jsonl.gz");
        let temporary_gzip_path = final_path.with_extension("jsonl.gz.tmp");
        if gzip_path.exists() && verify_gzip(&gzip_path).is_ok() {
            remove_file_if_present(&temporary_gzip_path)?;
            remove_file_if_present(&finalizing_path)?;
            continue;
        }
        if temporary_gzip_path.exists() && verify_gzip(&temporary_gzip_path).is_ok() {
            fs::rename(&temporary_gzip_path, &gzip_path)?;
            remove_file_if_present(&finalizing_path)?;
            continue;
        }
        remove_file_if_present(&temporary_gzip_path)?;
        publish_finalizing_file(&finalizing_path, &final_path)?;
    }
    let temporary_files = fs::read_dir(directory)?
        .filter_map(|entry| entry.ok().map(|entry| entry.path()))
        .filter(|path| {
            path.file_name()
                .and_then(|value| value.to_str())
                .is_some_and(|name| name.ends_with(".jsonl.gz.tmp"))
        })
        .collect::<Vec<_>>();
    for temporary_path in temporary_files {
        if temporary_path
            .metadata()
            .ok()
            .and_then(|metadata| metadata.modified().ok())
            .and_then(|modified| modified.elapsed().ok())
            .is_some_and(|age| age < minimum_age)
        {
            continue;
        }
        let gzip_path = temporary_path.with_extension("");
        if verify_gzip(&temporary_path).is_ok() && !gzip_path.exists() {
            fs::rename(&temporary_path, gzip_path)?;
        } else {
            remove_file_if_present(&temporary_path)?;
        }
    }
    Ok(())
}

#[cfg(unix)]
struct RotationLock {
    _file: File,
}

#[cfg(unix)]
impl RotationLock {
    fn acquire(directory: &Path, nonblocking: bool) -> Result<Option<Self>> {
        let path = directory.join(".rotation.lock");
        let file = OpenOptions::new()
            .create(true)
            .read(true)
            .write(true)
            .open(&path)
            .with_context(|| format!("failed to open {}", path.display()))?;
        let operation = libc::LOCK_EX | if nonblocking { libc::LOCK_NB } else { 0 };
        loop {
            // SAFETY: `file` owns a valid descriptor for the duration of the
            // call and remains alive in the guard while the lock is held.
            let result = unsafe { libc::flock(file.as_raw_fd(), operation) };
            if result == 0 {
                return Ok(Some(Self { _file: file }));
            }
            let error = std::io::Error::last_os_error();
            if error.kind() == std::io::ErrorKind::Interrupted {
                continue;
            }
            if nonblocking && error.kind() == std::io::ErrorKind::WouldBlock {
                return Ok(None);
            }
            return Err(error).with_context(|| {
                format!(
                    "failed to lock observability rotations in {}",
                    directory.display()
                )
            });
        }
    }
}

fn verify_gzip(path: &Path) -> Result<()> {
    let mut decoder = GzDecoder::new(File::open(path)?);
    std::io::copy(&mut decoder, &mut std::io::sink())?;
    Ok(())
}

fn enforce_retention(settings: &ObservabilitySettings) -> Result<()> {
    let cutoff = SystemTime::now()
        .checked_sub(Duration::from_secs(
            settings.retention_days.saturating_mul(86_400),
        ))
        .unwrap_or(UNIX_EPOCH);
    let mut archives = Vec::new();
    let mut protected_active_bytes = 0_u64;
    let writer_snapshots = read_health_snapshots(&settings.directory).unwrap_or_default();
    for entry in fs::read_dir(&settings.directory)? {
        let entry = entry?;
        let path = entry.path();
        let name = path
            .file_name()
            .and_then(|value| value.to_str())
            .unwrap_or("")
            .to_owned();
        if name == "health.json" {
            continue;
        }
        let metadata = match entry.metadata() {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            Err(error) => return Err(error.into()),
        };
        let modified = metadata.modified().unwrap_or(UNIX_EPOCH);
        if name.ends_with(".active.jsonl") {
            let confirmed_inactive = writer_snapshots.iter().any(|writer| {
                writer.writer_state != "RUNNING"
                    && name
                        == format!(
                            "{}.{}.active.jsonl",
                            safe_component(&writer.service),
                            safe_component(&writer.run_id)
                        )
            });
            if confirmed_inactive && modified < cutoff {
                remove_file_if_present(&path)?;
            } else {
                // Live or unowned files are protected. Unknown ownership must
                // fail safe because another process may still be writing.
                protected_active_bytes = protected_active_bytes.saturating_add(metadata.len());
            }
            continue;
        }
        if name.starts_with("health.") && name.ends_with(".json") {
            if modified < cutoff {
                remove_file_if_present(&path)?;
            }
            continue;
        }
        if name.ends_with(".jsonl.finalizing") || name.ends_with(".jsonl.gz.tmp") {
            protected_active_bytes = protected_active_bytes.saturating_add(metadata.len());
        } else if name.ends_with(".jsonl.gz") {
            if modified < cutoff {
                remove_file_if_present(&path)?;
            } else {
                archives.push((modified, metadata.len(), path));
            }
        } else if name.ends_with(".jsonl") && modified < cutoff {
            remove_file_if_present(&path)?;
        } else if name.ends_with(".jsonl") {
            archives.push((modified, metadata.len(), path));
        }
    }
    archives.sort_by_key(|(modified, _, _)| *modified);
    let mut total = protected_active_bytes
        .saturating_add(archives.iter().map(|(_, size, _)| *size).sum::<u64>());
    for (_, size, path) in archives {
        if total <= settings.max_total_bytes {
            break;
        }
        remove_file_if_present(&path)?;
        total = total.saturating_sub(size);
    }
    Ok(())
}

fn remove_file_if_present(path: &Path) -> Result<()> {
    match fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error.into()),
    }
}

fn write_health_snapshot(
    settings: &ObservabilitySettings,
    identity: &ProcessIdentity,
    health: &WriterHealth,
    writer_state: &str,
) -> Result<()> {
    let snapshot = ObservabilityHealthSnapshot {
        service: identity.service.clone(),
        session_id: identity.session_id.clone(),
        run_id: identity.run_id.clone(),
        pid: std::process::id(),
        updated_at: Utc::now().to_rfc3339_opts(SecondsFormat::Millis, true),
        writer_state: writer_state.to_owned(),
        writer_healthy: writer_state != "FAILED",
        queue_capacity: settings.queue_capacity,
        queued_events: health.queued_events.load(Ordering::Relaxed),
        dropped_debug_trace: health.dropped_debug_trace.load(Ordering::Relaxed),
        dropped_critical: health.dropped_critical.load(Ordering::Relaxed),
        last_error: health
            .last_error
            .lock()
            .ok()
            .and_then(|value| value.clone()),
        disk_available_bytes: available_bytes(&settings.directory),
        rotated_archives: health.rotated_archives.load(Ordering::Relaxed),
        last_rotation_at: health
            .last_rotation_at
            .lock()
            .ok()
            .and_then(|value| value.clone()),
        last_archive_path: health
            .last_archive_path
            .lock()
            .ok()
            .and_then(|value| value.clone()),
        last_rotation_error: health
            .last_rotation_error
            .lock()
            .ok()
            .and_then(|value| value.clone()),
    };
    let health_name = format!(
        "health.{}.{}.json",
        safe_component(&identity.service),
        safe_component(&identity.run_id)
    );
    let process_path = settings.directory.join(health_name);
    let process_temporary = process_path.with_extension("json.tmp");
    fs::write(&process_temporary, serde_json::to_vec_pretty(&snapshot)?)?;
    fs::rename(process_temporary, process_path)?;
    let temporary = settings.directory.join(format!(
        "health.json.{}.tmp",
        safe_component(&identity.run_id)
    ));
    let final_path = settings.directory.join("health.json");
    fs::write(&temporary, serde_json::to_vec_pretty(&snapshot)?)?;
    fs::rename(temporary, final_path)?;
    Ok(())
}

pub fn read_events(directory: &Path) -> Result<Vec<ObservabilityEvent>> {
    let mut events = Vec::new();
    visit_events(directory, |event| {
        events.push(event);
        Ok(())
    })?;
    events.sort_by(compare_event_timestamps);
    Ok(events)
}

fn visit_events(
    directory: &Path,
    mut visitor: impl FnMut(ObservabilityEvent) -> Result<()>,
) -> Result<()> {
    let mut paths = fs::read_dir(directory)?
        .filter_map(|entry| entry.ok().map(|entry| entry.path()))
        .filter(|path| {
            let name = path
                .file_name()
                .and_then(|value| value.to_str())
                .unwrap_or("");
            name.ends_with(".jsonl")
                || name.ends_with(".jsonl.gz")
                || name.ends_with(".jsonl.finalizing")
        })
        .collect::<Vec<_>>();
    paths.sort();
    for path in paths {
        if path.extension().and_then(|value| value.to_str()) == Some("gz") {
            let decoder = GzDecoder::new(File::open(&path)?);
            visit_jsonl(BufReader::new(decoder), &path, &mut visitor)?;
        } else {
            visit_jsonl(BufReader::new(File::open(&path)?), &path, &mut visitor)?;
        }
    }
    Ok(())
}

pub fn query_events(
    directory: &Path,
    query: &ObservabilityQuery,
) -> Result<Vec<ObservabilityEvent>> {
    let since = query
        .since
        .as_deref()
        .map(chrono::DateTime::parse_from_rfc3339)
        .transpose()
        .context("--since must be RFC3339")?;
    let until = query
        .until
        .as_deref()
        .map(chrono::DateTime::parse_from_rfc3339)
        .transpose()
        .context("--until must be RFC3339")?;
    anyhow::ensure!(
        !matches!((since, until), (Some(since), Some(until)) if since > until),
        "--since must not be later than --until"
    );
    let linked_sessions = query
        .session_id
        .as_deref()
        .map(|session_id| linked_sessions_from_directory(directory, session_id))
        .transpose()?;
    let mut matching = VecDeque::with_capacity(query.limit.min(10_000));
    visit_events(directory, |event| {
        let session_matches = linked_sessions
            .as_ref()
            .is_none_or(|sessions| session_matches_set(sessions, &event));
        if session_matches && query.matches_without_session(&event) && query.limit > 0 {
            matching.push_back(event);
            if matching.len() > query.limit {
                matching.pop_front();
            }
        }
        Ok(())
    })?;
    let mut events = matching.into_iter().collect::<Vec<_>>();
    events.sort_by(compare_event_timestamps);
    Ok(events)
}

pub fn module_health_status(
    directory: &Path,
    session_id: Option<&str>,
) -> Result<Vec<ModuleHealthStatus>> {
    let mut latest = BTreeMap::<(String, String, String), ModuleHealthStatus>::new();
    let linked_sessions = session_id
        .map(|session_id| linked_sessions_from_directory(directory, session_id))
        .transpose()?;
    visit_events(directory, |event| {
        if linked_sessions
            .as_ref()
            .is_some_and(|sessions| !session_matches_set(sessions, &event))
        {
            return Ok(());
        }
        let state = event
            .fields
            .get("health_state")
            .and_then(|value| value.as_str())
            .map(ToOwned::to_owned);
        let key = (
            event.service.clone(),
            event.module.clone(),
            event.run_id.clone(),
        );
        let status = latest.entry(key).or_insert_with(|| ModuleHealthStatus {
            service: event.service.clone(),
            module: event.module.clone(),
            session_id: event.session_id.clone(),
            run_id: event.run_id.clone(),
            state: None,
            last_event_code: String::new(),
            last_event_at: String::new(),
            last_message: String::new(),
            error_count: 0,
        });
        if state.is_some() {
            status.state = state;
        }
        status.last_event_code = event.event_code;
        status.last_event_at = event.timestamp;
        status.last_message = event.message;
        if event.level == "ERROR" {
            status.error_count = status.error_count.saturating_add(
                1 + event
                    .fields
                    .get("suppressed_count")
                    .and_then(|value| value.as_u64())
                    .unwrap_or(0),
            );
        }
        Ok(())
    })?;
    Ok(latest.into_values().collect())
}

pub fn read_health_snapshot(directory: &Path) -> Result<ObservabilityHealthSnapshot> {
    let path = directory.join("health.json");
    serde_json::from_slice(&fs::read(&path)?).with_context(|| format!("invalid {}", path.display()))
}

pub fn read_health_snapshots(directory: &Path) -> Result<Vec<ObservabilityHealthSnapshot>> {
    let mut snapshots = Vec::new();
    for entry in fs::read_dir(directory)? {
        let path = entry?.path();
        let name = path
            .file_name()
            .and_then(|value| value.to_str())
            .unwrap_or("");
        if name.starts_with("health.") && name.ends_with(".json") && name != "health.json" {
            let mut snapshot: ObservabilityHealthSnapshot =
                serde_json::from_slice(&fs::read(&path)?)
                    .with_context(|| format!("invalid {}", path.display()))?;
            let heartbeat_stale = chrono::DateTime::parse_from_rfc3339(&snapshot.updated_at)
                .ok()
                .is_none_or(|updated| {
                    Utc::now().signed_duration_since(updated.with_timezone(&Utc))
                        > chrono::Duration::seconds(5)
                });
            if snapshot.writer_state == "RUNNING"
                && (!process_is_alive(snapshot.pid) || heartbeat_stale)
            {
                snapshot.writer_state = "STALE".to_owned();
                snapshot.writer_healthy = false;
            }
            snapshots.push(snapshot);
        }
    }
    snapshots.sort_by(|left, right| left.run_id.cmp(&right.run_id));
    Ok(snapshots)
}

pub fn doctor_observability(directory: &Path) -> Result<ObservabilityDoctorReport> {
    fs::create_dir_all(directory)?;
    let probe = directory.join(format!(".doctor-{}", std::process::id()));
    let directory_writable = fs::write(&probe, b"probe")
        .and_then(|_| fs::remove_file(&probe))
        .is_ok();
    let health_snapshot_readable = read_health_snapshot(directory).is_ok();
    let writers = read_health_snapshots(directory).unwrap_or_default();
    let unhealthy_writers = writers
        .iter()
        .filter(|snapshot| !snapshot.writer_healthy)
        .count();
    let rotation_error_writers = writers
        .iter()
        .filter(|snapshot| snapshot.last_rotation_error.is_some())
        .count();
    let missing_rotation_archives = writers
        .iter()
        .filter_map(|snapshot| snapshot.last_archive_path.as_deref())
        .map(PathBuf::from)
        .map(|path| {
            if path.is_absolute() {
                path
            } else {
                directory.join(path)
            }
        })
        .filter(|path| !path.exists())
        .collect::<Vec<_>>();
    let writer_snapshots = writers.len();
    let dropped_critical = writers
        .iter()
        .map(|snapshot| snapshot.dropped_critical)
        .sum::<u64>();
    let mut registered = HashSet::new();
    if directory.is_dir() {
        visit_events(directory, |event| {
            if event.event_code == "module.registered" {
                registered.insert((event.service, event.module, event.run_id));
            }
            Ok(())
        })?;
    }
    let mut event_files = 0;
    let mut active_files = 0;
    let mut stale_active_files = Vec::new();
    let mut gzip_files_checked = 0;
    let mut corrupt_gzip_files = Vec::new();
    let mut incomplete_rotation_files = Vec::new();
    for entry in fs::read_dir(directory)? {
        let path = entry?.path();
        let name = path
            .file_name()
            .and_then(|value| value.to_str())
            .unwrap_or("");
        if name.ends_with(".jsonl") || name.ends_with(".jsonl.gz") {
            event_files += 1;
        }
        if name.ends_with(".active.jsonl") {
            active_files += 1;
            let owned_by_running_writer = writers.iter().any(|writer| {
                writer.writer_state == "RUNNING"
                    && writer.writer_healthy
                    && name
                        == format!(
                            "{}.{}.active.jsonl",
                            safe_component(&writer.service),
                            safe_component(&writer.run_id)
                        )
            });
            if !owned_by_running_writer {
                stale_active_files.push(path.clone());
            }
        }
        if name.ends_with(".jsonl.gz") {
            gzip_files_checked += 1;
            if verify_gzip(&path).is_err() {
                corrupt_gzip_files.push(path.clone());
            }
        }
        if name.ends_with(".jsonl.finalizing") || name.ends_with(".jsonl.gz.tmp") {
            incomplete_rotation_files.push(path);
        }
    }
    let healthy = directory_writable
        && health_snapshot_readable
        && unhealthy_writers == 0
        && rotation_error_writers == 0
        && dropped_critical == 0
        && !registered.is_empty()
        && stale_active_files.is_empty()
        && corrupt_gzip_files.is_empty()
        && incomplete_rotation_files.is_empty()
        && missing_rotation_archives.is_empty();
    Ok(ObservabilityDoctorReport {
        healthy,
        directory: directory.to_path_buf(),
        directory_writable,
        health_snapshot_readable,
        writer_snapshots,
        unhealthy_writers,
        rotation_error_writers,
        dropped_critical,
        registered_modules: registered.len(),
        active_files,
        stale_active_files,
        event_files,
        gzip_files_checked,
        corrupt_gzip_files,
        incomplete_rotation_files,
        missing_rotation_archives,
    })
}

fn visit_jsonl(
    mut reader: impl BufRead,
    path: &Path,
    visitor: &mut impl FnMut(ObservabilityEvent) -> Result<()>,
) -> Result<()> {
    let active = path
        .file_name()
        .and_then(|value| value.to_str())
        .is_some_and(|name| name.ends_with(".active.jsonl"));
    let mut index = 0;
    loop {
        let mut line = String::new();
        let bytes = reader.read_line(&mut line)?;
        if bytes == 0 {
            break;
        }
        index += 1;
        if active && !line.ends_with('\n') {
            break;
        }
        if line.trim().is_empty() {
            continue;
        }
        let event: ObservabilityEvent = serde_json::from_str(&line).with_context(|| {
            format!("invalid observability JSON at {}:{}", path.display(), index)
        })?;
        anyhow::ensure!(
            event.schema == OBSERVABILITY_EVENT_SCHEMA_V1,
            "unsupported observability schema at {}:{}",
            path.display(),
            index
        );
        visitor(event)?;
    }
    Ok(())
}

fn safe_component(value: &str) -> String {
    value
        .chars()
        .map(|character| {
            if character.is_ascii_alphanumeric() || matches!(character, '-' | '_') {
                character
            } else {
                '_'
            }
        })
        .collect()
}

#[cfg(unix)]
fn file_identity(metadata: &fs::Metadata) -> u128 {
    use std::os::unix::fs::MetadataExt;
    (u128::from(metadata.dev()) << 64) | u128::from(metadata.ino())
}

#[cfg(not(unix))]
fn file_identity(metadata: &fs::Metadata) -> u128 {
    metadata
        .created()
        .or_else(|_| metadata.modified())
        .ok()
        .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
        .map(|duration| duration.as_nanos())
        .unwrap_or(u128::from(metadata.len()))
}

#[cfg(unix)]
fn process_is_alive(pid: u32) -> bool {
    if pid == 0 {
        return false;
    }
    let result = unsafe { libc::kill(pid as libc::pid_t, 0) };
    result == 0 || std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM)
}

#[cfg(not(unix))]
fn process_is_alive(_pid: u32) -> bool {
    true
}

#[cfg(unix)]
fn available_bytes(path: &Path) -> Option<u64> {
    use std::ffi::CString;
    use std::os::unix::ffi::OsStrExt;
    let path = CString::new(path.as_os_str().as_bytes()).ok()?;
    let mut stats = std::mem::MaybeUninit::<libc::statvfs>::uninit();
    let result = unsafe { libc::statvfs(path.as_ptr(), stats.as_mut_ptr()) };
    if result != 0 {
        return None;
    }
    let stats = unsafe { stats.assume_init() };
    Some(u64::from(stats.f_bavail).saturating_mul(stats.f_frsize))
}

#[cfg(not(unix))]
fn available_bytes(_path: &Path) -> Option<u64> {
    None
}

pub fn redact_sensitive(input: &str) -> String {
    let mut output = input.to_owned();
    for key in [
        "token",
        "api_key",
        "apikey",
        "api-secret",
        "api_secret",
        "signature",
        "secret",
        "password",
    ] {
        output = redact_assignment(&output, key);
    }
    redact_auth_scheme(&redact_auth_scheme(&output, "bearer "), "basic ")
}

fn redact_json_value(value: &mut serde_json::Value) {
    match value {
        serde_json::Value::String(text) => *text = redact_sensitive(text),
        serde_json::Value::Array(values) => {
            for value in values {
                redact_json_value(value);
            }
        }
        serde_json::Value::Object(values) => {
            for (key, value) in values {
                if is_sensitive_key(key) {
                    *value = "[REDACTED]".into();
                } else {
                    redact_json_value(value);
                }
            }
        }
        _ => {}
    }
}

fn is_sensitive_key(key: &str) -> bool {
    [
        "token",
        "api_key",
        "apikey",
        "api-secret",
        "api_secret",
        "secret",
        "signature",
        "password",
        "authorization",
    ]
    .contains(&key.to_ascii_lowercase().as_str())
}

fn redact_fields(fields: &mut BTreeMap<String, serde_json::Value>) {
    for (key, value) in fields {
        if is_sensitive_key(key) {
            *value = serde_json::Value::String("[REDACTED]".to_owned());
        } else {
            redact_json_value(value);
        }
    }
}

fn redact_assignment(input: &str, key: &str) -> String {
    let lower = input.to_ascii_lowercase();
    let mut cursor = 0;
    let mut output = String::with_capacity(input.len());
    while let Some(relative) = lower[cursor..].find(key) {
        let start = cursor + relative;
        let after_key = start + key.len();
        output.push_str(&input[cursor..after_key]);
        let suffix = &input[after_key..];
        let Some(separator_offset) = suffix
            .char_indices()
            .take_while(|(_, value)| value.is_whitespace() || matches!(value, '\'' | '"'))
            .map(|(offset, value)| offset + value.len_utf8())
            .last()
            .or(Some(0))
            .filter(|offset| {
                suffix[*offset..]
                    .chars()
                    .next()
                    .is_some_and(|value| matches!(value, '=' | ':'))
            })
        else {
            cursor = after_key;
            continue;
        };
        let separator_end = after_key + separator_offset + 1;
        output.push_str(&input[after_key..separator_end]);
        let value_start = separator_end
            + input[separator_end..]
                .chars()
                .take_while(|value| value.is_whitespace() || matches!(value, '\'' | '"'))
                .map(char::len_utf8)
                .sum::<usize>();
        output.push_str(&input[separator_end..value_start]);
        output.push_str("[REDACTED]");
        let value_len = input[value_start..]
            .find(|value: char| {
                value.is_whitespace() || matches!(value, '&' | ',' | '}' | '\'' | '"')
            })
            .unwrap_or(input.len() - value_start);
        cursor = value_start + value_len;
    }
    output.push_str(&input[cursor..]);
    output
}

fn redact_auth_scheme(input: &str, scheme: &str) -> String {
    let mut output = input.to_owned();
    let mut cursor = 0;
    loop {
        let lower = output.to_ascii_lowercase();
        let Some(relative) = lower[cursor..].find(scheme) else {
            return output;
        };
        let value_start = cursor + relative + scheme.len();
        let value_len = output[value_start..]
            .find(char::is_whitespace)
            .unwrap_or(output.len() - value_start);
        output.replace_range(value_start..value_start + value_len, "[REDACTED]");
        cursor = value_start + "[REDACTED]".len();
    }
}

fn new_id(prefix: &str) -> String {
    static SEQUENCE: AtomicU64 = AtomicU64::new(0);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let sequence = SEQUENCE.fetch_add(1, Ordering::Relaxed);
    format!("{prefix}-{nanos:x}-{:x}-{sequence:x}", std::process::id())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    #[test]
    fn observability_rotation_waits_for_the_directory_lock() {
        let directory = std::env::temp_dir().join(new_id("observability-live-rotation-lock"));
        fs::create_dir_all(&directory).unwrap();
        let active = directory.join("collector.run.active.jsonl");
        fs::write(&active, b"one\n").unwrap();
        let held = RotationLock::acquire(&directory, false)
            .unwrap()
            .expect("blocking lock is acquired");
        let rotation_path = active.clone();
        let (done_tx, done_rx) = mpsc::channel();
        let worker = std::thread::spawn(move || {
            let result = finalize_active_file(&rotation_path, "20260916T01");
            done_tx.send(result).unwrap();
        });

        assert!(
            done_rx.recv_timeout(Duration::from_millis(100)).is_err(),
            "live rotation must wait while recovery owns the directory lock"
        );
        drop(held);
        done_rx
            .recv_timeout(Duration::from_secs(2))
            .expect("rotation completes after lock release")
            .unwrap();
        worker.join().unwrap();
        assert!(
            directory
                .join("collector.run.20260916T01.jsonl.gz")
                .is_file()
        );
        fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn legacy_health_snapshot_defaults_rotation_diagnostics() {
        let snapshot: ObservabilityHealthSnapshot = serde_json::from_str(
            r#"{
                "writer_healthy": true,
                "queue_capacity": 1,
                "queued_events": 0,
                "dropped_debug_trace": 0,
                "last_error": null,
                "disk_available_bytes": 10
            }"#,
        )
        .unwrap();

        assert_eq!(snapshot.rotated_archives, 0);
        assert_eq!(snapshot.last_rotation_at, None);
        assert_eq!(snapshot.last_archive_path, None);
        assert_eq!(snapshot.last_rotation_error, None);
    }

    #[test]
    fn observability_rotation_preserves_events_across_hour_boundary() {
        let directory = std::env::temp_dir().join(new_id("observability-hour-boundary"));
        fs::create_dir_all(&directory).unwrap();
        let settings = ObservabilitySettings {
            directory: directory.clone(),
            terminal_enabled: false,
            ..ObservabilitySettings::default()
        };
        let identity = ProcessIdentity::with_ids("collector", "session-hour", "run-hour");
        let context = ModuleContext::new(
            identity.clone(),
            ModuleDescriptor::new(
                "source",
                ObservabilityLayer::Market,
                "v1",
                ModuleKind::MarketSource,
            ),
        );
        let (sender, receiver) = mpsc::sync_channel(8);
        let health = Arc::new(WriterHealth::default());
        let stop = Arc::new(AtomicBool::new(false));
        let writer_settings = settings.clone();
        let writer_identity = identity.clone();
        let writer_health = Arc::clone(&health);
        let writer_stop = Arc::clone(&stop);
        let worker = std::thread::spawn(move || {
            writer_loop(
                receiver,
                &writer_settings,
                &writer_identity,
                &writer_health,
                &writer_stop,
            )
        });
        let now = Utc::now();
        let mut first = context.event(tracing::Level::INFO, "test.first", "first hour");
        first.timestamp = now.to_rfc3339_opts(SecondsFormat::Millis, true);
        let mut second = context.event(tracing::Level::INFO, "test.second", "second hour");
        second.timestamp =
            (now + chrono::Duration::hours(1)).to_rfc3339_opts(SecondsFormat::Millis, true);
        sender.send(WriterMessage::Event(first)).unwrap();
        sender.send(WriterMessage::Event(second)).unwrap();
        drop(sender);
        stop.store(true, Ordering::Release);
        worker.join().unwrap().unwrap();

        let events = read_events(&directory).unwrap();
        assert_eq!(
            events
                .iter()
                .map(|event| event.event_code.as_str())
                .collect::<Vec<_>>(),
            vec!["test.first", "test.second"]
        );
        assert_eq!(health.rotated_archives.load(Ordering::Relaxed), 2);
        assert_eq!(
            fs::read_dir(&directory)
                .unwrap()
                .filter_map(Result::ok)
                .filter(|entry| entry.file_name().to_string_lossy().ends_with(".jsonl.gz"))
                .count(),
            2
        );
        fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn doctor_reports_a_missing_last_rotation_archive() {
        let directory = std::env::temp_dir().join(new_id("observability-missing-archive"));
        fs::create_dir_all(&directory).unwrap();
        let settings = ObservabilitySettings {
            directory: directory.clone(),
            ..ObservabilitySettings::default()
        };
        let health = WriterHealth::default();
        health.rotated_archives.store(1, Ordering::Relaxed);
        *health.last_rotation_at.lock().unwrap() =
            Some(Utc::now().to_rfc3339_opts(SecondsFormat::Millis, true));
        *health.last_archive_path.lock().unwrap() = Some("missing.jsonl.gz".into());
        write_health_snapshot(
            &settings,
            &ProcessIdentity::with_ids("collector", "session", "run"),
            &health,
            "RUNNING",
        )
        .unwrap();

        let report = doctor_observability(&directory).unwrap();

        assert_eq!(
            report.missing_rotation_archives,
            vec![directory.join("missing.jsonl.gz")]
        );
        assert!(!report.healthy);
        fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn retention_counts_but_never_deletes_active_files() {
        let directory = std::env::temp_dir().join(new_id("observability-retention"));
        fs::create_dir_all(&directory).unwrap();
        let active = directory.join("collector.run.active.jsonl");
        let archive = directory.join("collector.run.20260915T01.jsonl.gz");
        fs::write(&active, b"active").unwrap();
        fs::write(&archive, b"archive").unwrap();
        let settings = ObservabilitySettings {
            directory: directory.clone(),
            max_total_bytes: 0,
            ..ObservabilitySettings::default()
        };

        enforce_retention(&settings).unwrap();

        assert!(active.is_file(), "active writer file must be protected");
        assert!(!archive.exists(), "oldest closed archive should be pruned");
        fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn startup_recovers_an_interrupted_rotation() {
        let directory = std::env::temp_dir().join(new_id("observability-rotation-recovery"));
        fs::create_dir_all(&directory).unwrap();
        let finalizing = directory.join("collector.run.20260915T01.jsonl.finalizing");
        let temporary = directory.join("collector.run.20260915T01.jsonl.gz.tmp");
        fs::write(&finalizing, b"one\ntwo\n").unwrap();
        fs::write(&temporary, b"truncated gzip").unwrap();

        recover_incomplete_rotations(&directory, Duration::ZERO).unwrap();

        let archive = directory.join("collector.run.20260915T01.jsonl.gz");
        assert!(archive.is_file());
        assert!(!finalizing.exists());
        assert!(!temporary.exists());
        let mut decoded = String::new();
        GzDecoder::new(File::open(archive).unwrap())
            .read_to_string(&mut decoded)
            .unwrap();
        assert_eq!(decoded, "one\ntwo\n");
        fs::remove_dir_all(directory).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn recovery_skips_artifacts_owned_by_a_live_writer() {
        let directory = std::env::temp_dir().join(new_id("observability-rotation-lock"));
        fs::create_dir_all(&directory).unwrap();
        let finalizing = directory.join("collector.run.20260915T01.jsonl.finalizing");
        fs::write(&finalizing, b"one\n").unwrap();
        let settings = ObservabilitySettings {
            directory: directory.clone(),
            ..ObservabilitySettings::default()
        };
        write_health_snapshot(
            &settings,
            &ProcessIdentity::with_ids("collector", "session", "run"),
            &WriterHealth::default(),
            "RUNNING",
        )
        .unwrap();

        recover_incomplete_rotations(&directory, Duration::ZERO).unwrap();
        assert!(
            finalizing.is_file(),
            "active rotation must retain ownership"
        );

        fs::remove_file(directory.join("health.collector.run.json")).unwrap();
        recover_incomplete_rotations(&directory, Duration::ZERO).unwrap();
        assert!(!finalizing.exists());
        assert!(
            directory
                .join("collector.run.20260915T01.jsonl.gz")
                .is_file()
        );
        fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn duplicate_error_policy_is_bounded_and_expires_old_keys() {
        let now = SystemTime::now();
        let mut errors = HashMap::new();
        for index in 0..(MAX_DUPLICATE_ERROR_KEYS + 20) {
            errors.insert(
                format!("error-{index}"),
                DuplicateError {
                    first_seen: now - Duration::from_secs(120),
                    suppressed: 1,
                },
            );
        }

        prune_duplicate_errors(&mut errors, now, Duration::from_secs(60));

        assert!(errors.len() <= MAX_DUPLICATE_ERROR_KEYS);
        assert!(
            errors.is_empty(),
            "expired aggregation keys must be removed"
        );
    }
}
