//! Sampled, as-of same-wall process evidence. Not a complete event tape and not
//! an inference input. Old collection files and frozen models are never edited.
use crate::{
    dynamic_wall_lifecycle::{LifecycleFeatures, LifecyclePoint, project_sampled_terminal_episode},
    joint_microstructure_rebuild::live_wall::{check_seal, seal},
};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::{Path, PathBuf},
    time::Instant,
};
use trading_core::{
    liquidity_domain::LiquiditySide,
    liquidity_wall_v2::{WallInterpretationV2, WallLifecycleStateV2},
};
use trading_infra::{
    liquidity_wall_storage::available_space_bytes,
    liquidity_wall_v2_client::SourcedWallSnapshot,
    process_lock::AdvisoryFileLock,
    storage::{
        atomic_file::{self, Durability, WritePolicy},
        atomic_json,
    },
};

pub const PROTOCOL: &str = "wall_process_collection.v1";
pub const PROJECTION_PROTOCOL_V2: &str = "wall_process_projection.v2";
const WINDOW: i64 = 600000;
const CUT: i64 = 180000;
const MAX_GAP: i64 = 2000;
const MAX_POINTS: usize = 65536;
const MAX_FRAMES: usize = 2048;

mod chunks;
mod projection;
mod source_diagnostics;
pub use source_diagnostics::{ProcessSourceDiagnostics, ProcessSourceEvidence};

/// Read old inline or new chunked evidence without materializing a whole new
/// window. Callers must discard any partial result if verification fails.
pub fn visit_process_frames(
    path: &Path,
    accept: impl FnMut(ProcessFrame) -> Result<()>,
) -> Result<()> {
    let row = read_record(path)?;
    chunks::visit(
        path.parent().context("PROCESS_EVIDENCE_PARENT")?,
        &row,
        accept,
    )
}

fn replay_window(window: &Path, row: &Value) -> Result<ProcessFeatures> {
    let start = row["window_start_ms"]
        .as_i64()
        .context("PROCESS_WINDOW_IDENTITY")?;
    if row["features"]["projection_protocol"] == PROJECTION_PROTOCOL_V2 {
        let mut projector = projection::SegmentedProjector::new(start);
        chunks::visit_v2(window, row, |frame| {
            projector.push(frame);
            Ok(())
        })?;
        return projector.finish();
    }
    if row.get("storage_protocol").is_none() {
        // Old files already have their original 64 MiB / 65,536-point bounds.
        // Do not apply new active-identity limits to previously valid evidence.
        let mut frames = vec![];
        chunks::visit(window, row, |frame| {
            frames.push(frame);
            Ok(())
        })?;
        return project_process(&frames, start, start + CUT);
    }
    let mut projector = projection::Projector::new(start);
    chunks::visit(window, row, |frame| {
        projector.push(frame);
        Ok(())
    })?;
    projector.finish()
}

fn replay_matches_saved_features(row: &Value, replayed: ProcessFeatures) -> Result<bool> {
    let mut value = serde_json::to_value(replayed)?;
    // Old immutable records predate the additive quality_epoch field. Their
    // source frames are still replayed and validated, but their sealed JSON is
    // never rewritten merely to add derived provenance.
    if row["features"].get("quality_epoch").is_none()
        && let Some(object) = value.as_object_mut()
    {
        object.remove("quality_epoch");
    }
    Ok(value == row["features"])
}

/// Rebuilds a v2 projection from immutable, sealed evidence. The source file is
/// never rewritten; callers publish derived rows under a new protocol.
pub fn reproject_process_v2(path: &Path) -> Result<ProcessFeatures> {
    let row = read_record(path)?;
    let start = row["window_start_ms"]
        .as_i64()
        .context("PROCESS_WINDOW_IDENTITY")?;
    let mut projector = projection::SegmentedProjector::new(start);
    chunks::visit_v2(
        path.parent().context("PROCESS_EVIDENCE_PARENT")?,
        &row,
        |frame| {
            projector.push(frame);
            Ok(())
        },
    )?;
    projector.finish()
}

/// Loads one sealed process record and derives the current V2 projection while
/// retaining the immutable source-record checksum used by downstream joins.
pub fn load_process_v2_evidence(path: &Path) -> Result<(String, ProcessFeatures)> {
    let row = read_record(path)?;
    let hash = row["record_sha256"]
        .as_str()
        .context("PROCESS_EVIDENCE_HASH")?
        .to_owned();
    ensure!(
        hash.len() == 64 && hash.bytes().all(|byte| byte.is_ascii_hexdigit()),
        "PROCESS_EVIDENCE_HASH"
    );
    let features = reproject_process_v2(path)?;
    ensure!(
        features.projection_protocol.as_deref() == Some(PROJECTION_PROTOCOL_V2),
        "PROCESS_EVIDENCE_V2_REQUIRED"
    );
    Ok((hash, features))
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ProcessFrame {
    pub received_at_ms: i64,
    pub generated_at_ms: i64,
    pub source_run_id: String,
    pub run_id: String,
    pub config_hash: String,
    pub quality_epoch: Option<u64>,
    pub rejection: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_evidence: Option<ProcessSourceEvidence>,
    pub walls: Vec<LifecyclePoint>,
}
impl ProcessFrame {
    pub fn from_snapshot(s: &SourcedWallSnapshot, received: i64) -> Self {
        let snapshot = &s.snapshot;
        let depth =
            crate::adaptive_near_depth::ReceivedAdaptiveDepth::from_sourced_snapshot(s, received);
        let mut rejection = depth
            .validate_transition(
                None,
                crate::adaptive_near_depth::ClockPolicy::LocalAvailability,
            )
            .err()
            .map(|e| e.to_string());
        let source_evidence = Some(ProcessSourceEvidence::capture(
            s,
            received,
            rejection.clone(),
        ));
        if !snapshot.warmed_up
            || !snapshot.depth_sequence_continuous
            || [snapshot.depth_age_ms, snapshot.book_ticker_age_ms]
                .iter()
                .any(|age| age.is_none_or(|t| !(0..=MAX_GAP).contains(&t)))
            || source_diagnostics::trade_input_mode(snapshot, received) == "UNCONFIRMED"
        {
            rejection = Some("PROCESS_SOURCE_NOT_READY".into());
        }
        let generated = snapshot.generated_at.timestamp_millis();
        let mid = snapshot
            .adaptive_depth
            .as_ref()
            .map_or(0., |d| d.reference_mid_price);
        Self {
            received_at_ms: received,
            generated_at_ms: generated,
            source_run_id: s.source_run_id.clone().unwrap_or_default(),
            run_id: snapshot.run_id.clone(),
            config_hash: snapshot.config_hash.clone(),
            quality_epoch: snapshot
                .adaptive_depth
                .as_ref()
                .and_then(|d| d.local_clock.as_ref())
                .map(|c| c.quality_epoch),
            rejection,
            source_evidence,
            walls: snapshot
                .walls
                .iter()
                .map(|w| {
                    let present = w.book_presence.as_ref();
                    LifecyclePoint {
                        run_id: snapshot.run_id.clone(),
                        config_hash: w.config_hash.clone(),
                        wall_id: w.wall_id.clone(),
                        observed_at_ms: w.observed_at.timestamp_millis(),
                        available_at_ms: Some(received),
                        // Local sample identity, NOT an exchange or gap-detection sequence.
                        sequence: received.max(0) as u64,
                        bid: w.side == LiquiditySide::Below,
                        inner_price: w.inner_price,
                        outer_price: w.outer_price,
                        mid_price: mid,
                        quantity: w.current_quantity,
                        peak_quantity: w.peak_quantity,
                        executed: w.matched_trade_quantity,
                        cancelled: w.estimated_cancelled_quantity,
                        refilled: w.refilled_quantity,
                        distance_bps: w.current_distance_bps,
                        healthy: w.sources_fresh
                            && w.depth_sequence_continuous
                            && w.config_hash == snapshot.config_hash
                            && present.is_some_and(|p| {
                                p.observed_at_ms > 0
                                    && p.observed_at_ms <= generated
                                    && generated - p.observed_at_ms <= MAX_GAP
                            }),
                        attribution_complete: !w.attribution_pending
                            && !matches!(
                                w.state,
                                WallLifecycleStateV2::Unresolved
                                    | WallLifecycleStateV2::Unavailable
                            )
                            && !matches!(
                                w.interpretation,
                                WallInterpretationV2::Unresolved
                                    | WallInterpretationV2::Unavailable
                            ),
                        visible: present.is_some_and(|p| p.visible),
                    }
                })
                .collect(),
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ProcessFeatures {
    pub source_run_id: String,
    /// Quality epoch shared by every accepted source frame in this projection.
    /// Legacy serialized projections omit it and therefore remain readable.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub quality_epoch: Option<u64>,
    pub side_available: [bool; 2],
    pub episodes: Vec<LifecycleFeatures>,
    pub exclusions: BTreeMap<String, usize>,
    pub side_excluded_observations: [usize; 2],
    pub names: Vec<String>,
    pub values: Vec<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub projection_protocol: Option<String>,
    #[serde(default, skip_serializing_if = "is_zero_usize")]
    pub barrier_count: usize,
    #[serde(default, skip_serializing_if = "is_zero_i64")]
    pub barrier_duration_ms: i64,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub barrier_reasons: BTreeMap<String, usize>,
}

fn is_zero_usize(value: &usize) -> bool {
    *value == 0
}

fn is_zero_i64(value: &i64) -> bool {
    *value == 0
}

#[derive(Default)]
struct ProjectionAudit {
    protocol: Option<String>,
    barrier_count: usize,
    barrier_duration_ms: i64,
    barrier_reasons: BTreeMap<String, usize>,
}

fn count(reasons: &mut BTreeMap<String, usize>, reason: &str) {
    *reasons.entry(reason.into()).or_default() += 1;
}
fn finish_episode(
    points: &mut Vec<LifecyclePoint>,
    episodes: &mut Vec<LifecycleFeatures>,
    exclusions: &mut BTreeMap<String, usize>,
) {
    if points.len() > 1 {
        let end = points.last().and_then(|p| p.available_at_ms).unwrap_or(0);
        match project_sampled_terminal_episode(points, end, MAX_GAP) {
            Ok(features) => episodes.push(features),
            Err(e) => count(exclusions, &e.to_string()),
        }
    } else if !points.is_empty() {
        count(exclusions, "INSUFFICIENT_SAME_WALL_HISTORY");
    }
    points.clear();
}

pub fn project_process(
    frames: &[ProcessFrame],
    start: i64,
    cutoff: i64,
) -> Result<ProcessFeatures> {
    ensure!(
        start > 0 && start % WINDOW == 0 && cutoff == start + CUT,
        "PROCESS_WINDOW_CLOCK"
    );
    let rows: Vec<_> = frames
        .iter()
        .filter(|p| (start..=cutoff).contains(&p.received_at_ms))
        .collect();
    ensure!(
        rows.len() <= MAX_FRAMES && rows.iter().map(|r| r.walls.len()).sum::<usize>() <= MAX_POINTS,
        "PROCESS_EVIDENCE_LIMIT"
    );
    let first = rows.first().context("PROCESS_NO_RECEIPTS")?;
    let last = rows.last().unwrap();
    ensure!(
        first.received_at_ms - start <= MAX_GAP && cutoff - last.received_at_ms <= MAX_GAP,
        "PROCESS_WINDOW_COVERAGE_MISSING"
    );
    let mut histories: BTreeMap<String, Vec<LifecyclePoint>> = BTreeMap::new();
    let mut episodes = vec![];
    let mut exclusions = BTreeMap::new();
    let mut side_excluded_observations = [0; 2];
    let mut seen = false;
    for (i, frame) in rows.iter().enumerate() {
        ensure!(
            frame.rejection.is_none(),
            "PROCESS_INPUT_REJECTED:{}",
            frame.rejection.as_deref().unwrap_or("")
        );
        ensure!(
            !frame.source_run_id.is_empty()
                && !frame.run_id.is_empty()
                && !frame.config_hash.is_empty()
                && frame.source_run_id == first.source_run_id
                && frame.run_id == first.run_id
                && frame.config_hash == first.config_hash
                && frame.quality_epoch.is_some()
                && frame.quality_epoch == first.quality_epoch,
            "PROCESS_SOURCE_OR_EPOCH_CHANGED"
        );
        ensure!(
            frame.generated_at_ms > 0
                && frame.generated_at_ms <= frame.received_at_ms
                && frame.received_at_ms - frame.generated_at_ms <= MAX_GAP,
            "PROCESS_FRAME_CLOCK"
        );
        if i > 0 {
            let old = rows[i - 1];
            ensure!(
                frame.received_at_ms > old.received_at_ms
                    && frame.received_at_ms - old.received_at_ms <= MAX_GAP
                    && frame.generated_at_ms >= old.generated_at_ms,
                "PROCESS_RECEIPT_GAP_OR_ORDER"
            );
        }
        let mut ids = BTreeSet::new();
        for wall in &frame.walls {
            ensure!(
                ids.insert(wall.wall_id.clone()),
                "PROCESS_DUPLICATE_WALL_ID"
            );
            seen |= wall.visible;
            let history = histories.entry(wall.wall_id.clone()).or_default();
            let reason = if !wall.visible && history.is_empty() {
                Some("NOT_VISIBLE")
            } else if !wall.attribution_complete {
                Some("ATTRIBUTION_PENDING")
            } else if !wall.healthy {
                Some("WALL_EVIDENCE_UNHEALTHY")
            } else if wall.available_at_ms != Some(frame.received_at_ms)
                || wall.observed_at_ms > frame.generated_at_ms
                || wall.run_id != frame.run_id
                || wall.config_hash != frame.config_hash
            {
                Some("WALL_IDENTITY_OR_CLOCK")
            } else {
                None
            };
            if let Some(reason) = reason {
                side_excluded_observations[usize::from(!wall.bid)] += 1;
                finish_episode(history, &mut episodes, &mut exclusions);
                count(&mut exclusions, reason);
                continue;
            }
            if let Some(previous) = history.last() {
                let split = if wall.executed < previous.executed
                    || wall.cancelled < previous.cancelled
                    || wall.refilled < previous.refilled
                {
                    Some("COUNTER_RESET")
                } else if wall.bid != previous.bid
                    || wall.inner_price.to_bits() != previous.inner_price.to_bits()
                    || wall.outer_price.to_bits() != previous.outer_price.to_bits()
                {
                    Some("WALL_REGION_CHANGED")
                } else {
                    None
                };
                if let Some(reason) = split {
                    side_excluded_observations[usize::from(!wall.bid)] += 1;
                    finish_episode(history, &mut episodes, &mut exclusions);
                    count(&mut exclusions, reason);
                    // The reset frame cannot be the baseline of a fabricated large jump.
                    continue;
                }
            }
            let mut point = wall.clone();
            point.sequence = i as u64 + 1;
            history.push(point);
            if !wall.visible {
                finish_episode(history, &mut episodes, &mut exclusions);
            }
        }
        for (id, history) in histories.iter_mut() {
            if !ids.contains(id) && !history.is_empty() {
                finish_episode(history, &mut episodes, &mut exclusions);
                count(&mut exclusions, "WALL_DISAPPEARED_FROM_SNAPSHOT");
            }
        }
    }
    for history in histories.values_mut() {
        finish_episode(history, &mut episodes, &mut exclusions);
    }
    ensure!(seen, "PROCESS_NO_VISIBLE_WALL");
    ensure!(
        !episodes.is_empty(),
        "PROCESS_NO_VALID_EPISODE:{exclusions:?}"
    );
    aggregate(
        start,
        first.source_run_id.clone(),
        first.quality_epoch,
        episodes,
        exclusions,
        side_excluded_observations,
        ProjectionAudit::default(),
    )
}

/// Causality-preserving v2 projection. Short rejected intervals are explicit
/// barriers; wall identities and counters never cross them.
pub fn project_process_v2(
    frames: &[ProcessFrame],
    start: i64,
    cutoff: i64,
) -> Result<ProcessFeatures> {
    ensure!(cutoff == start + CUT, "PROCESS_WINDOW_CLOCK");
    let mut projector = projection::SegmentedProjector::new(start);
    for frame in frames.iter().cloned() {
        projector.push(frame);
    }
    projector.finish()
}

fn aggregate(
    start: i64,
    source_run_id: String,
    quality_epoch: Option<u64>,
    episodes: Vec<LifecycleFeatures>,
    exclusions: BTreeMap<String, usize>,
    side_excluded_observations: [usize; 2],
    audit: ProjectionAudit,
) -> Result<ProcessFeatures> {
    let mut names = vec![];
    let mut values = vec![];
    let mut side_available = [false; 2];
    for (side, bid) in [("bid", true), ("ask", false)] {
        let matched: Vec<_> = episodes.iter().filter(|p| p.bid == bid).collect();
        let index = usize::from(!bid);
        side_available[index] = !matched.is_empty();
        let n = matched.len().max(1) as f64;
        let mut spans: Vec<_> = matched
            .iter()
            .map(|p| (p.first_available_at_ms, p.last_available_at_ms))
            .collect();
        spans.sort_unstable();
        let mut covered_ms = 0;
        let mut end = start;
        for (a, b) in spans {
            covered_ms += (b - a.max(end)).max(0);
            end = end.max(b);
        }
        let fields = [
            ("available", f64::from(side_available[index])),
            ("log_sampled_episodes", (matched.len() as f64).ln_1p()),
            (
                "observed_wall_seconds",
                matched
                    .iter()
                    .map(|p| (p.last_available_at_ms - p.first_available_at_ms) as f64 / 1000.)
                    .sum(),
            ),
            ("time_coverage_fraction", covered_ms as f64 / CUT as f64),
            (
                "excluded_wall_observations",
                side_excluded_observations[index] as f64,
            ),
            (
                "log_executed_qty",
                matched.iter().map(|p| p.executed).sum::<f64>().ln_1p(),
            ),
            (
                "log_cancelled_qty",
                matched.iter().map(|p| p.cancelled).sum::<f64>().ln_1p(),
            ),
            (
                "log_refilled_qty",
                matched.iter().map(|p| p.refilled).sum::<f64>().ln_1p(),
            ),
            (
                "mean_executed_per_peak",
                matched.iter().map(|p| p.values[3]).sum::<f64>() / n,
            ),
            (
                "mean_cancelled_per_peak",
                matched.iter().map(|p| p.values[4]).sum::<f64>() / n,
            ),
            (
                "mean_refilled_per_peak",
                matched.iter().map(|p| p.values[5]).sum::<f64>() / n,
            ),
            (
                "mean_remaining_per_peak",
                matched.iter().map(|p| p.values[6]).sum::<f64>() / n,
            ),
            (
                "mean_distance_bps",
                matched.iter().map(|p| p.values[7]).sum::<f64>() / n,
            ),
            (
                "mean_distance_change_bps",
                matched.iter().map(|p| p.values[8]).sum::<f64>() / n,
            ),
            (
                "mean_pressure_aligned_response_bps",
                matched
                    .iter()
                    .map(|p| p.signed_price_response_bps)
                    .sum::<f64>()
                    / n,
            ),
            (
                "sampled_refill_intervals",
                matched
                    .iter()
                    .map(|p| p.sampled_refill_intervals as f64)
                    .sum(),
            ),
        ];
        for (field, value) in fields {
            names.push(format!("{side}_{field}"));
            values.push(value);
        }
    }
    ensure!(
        values.iter().all(|p| p.is_finite()),
        "PROCESS_FEATURE_OVERFLOW"
    );
    Ok(ProcessFeatures {
        source_run_id,
        quality_epoch,
        side_available,
        episodes,
        exclusions,
        side_excluded_observations,
        names,
        values,
        projection_protocol: audit.protocol,
        barrier_count: audit.barrier_count,
        barrier_duration_ms: audit.barrier_duration_ms,
        barrier_reasons: audit.barrier_reasons,
    })
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct ProcessProgress {
    pub schema_version: String,
    pub load_state: String,
    pub loaded: usize,
    pub paired: usize,
    pub pending: usize,
    pub rejected: usize,
    pub pair_rejected: usize,
    pub legacy_without_process: usize,
    pub latest_reason: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub latest_source_diagnostics: Option<ProcessSourceDiagnostics>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worker: Option<crate::wall_process_worker::ProcessWorkerHealth>,
}
impl Default for ProcessProgress {
    fn default() -> Self {
        Self {
            schema_version: "wall_process_progress.v1".into(),
            load_state: "READY".into(),
            loaded: 0,
            paired: 0,
            pending: 0,
            rejected: 0,
            pair_rejected: 0,
            legacy_without_process: 0,
            latest_reason: None,
            latest_source_diagnostics: None,
            worker: None,
        }
    }
}
impl ProcessProgress {
    pub fn line(&self) -> String {
        let source_summary = self
            .latest_source_diagnostics
            .as_ref()
            .map(ProcessSourceDiagnostics::summary)
            .filter(|s| !s.is_empty())
            .map(|s| format!("｜{s}"))
            .unwrap_or_else(|| {
                if self
                    .latest_reason
                    .as_deref()
                    .is_some_and(|s| s.contains("PROCESS_SOURCE_NOT_READY"))
                {
                    "｜来源细项未留档（旧样本）".into()
                } else {
                    String::new()
                }
            });
        format!(
            "过程样本 {}{}｜已加载{}｜可训练{}｜待配对{}｜排除{}｜旧样本缺过程{}{}",
            if self.load_state == "READY" {
                "加载完成"
            } else {
                &self.load_state
            },
            source_summary,
            self.loaded,
            self.paired,
            self.pending,
            self.rejected + self.pair_rejected,
            self.legacy_without_process,
            self.latest_reason
                .as_ref()
                .map(|s| format!("｜最近排除 {s}"))
                .unwrap_or_default()
        )
    }
}

pub struct ProcessStore {
    root: PathBuf,
    _lock: AdvisoryFileLock,
    reserve: u64,
    start: i64,
    frames: Vec<ProcessFrame>,
    points: usize,
    buffer_bytes: usize,
    window_frames: usize,
    window_bytes: usize,
    chunks: Vec<chunks::Chunk>,
    tracked_visible: BTreeSet<String>,
    omitted_inactive: usize,
    barrier: Option<String>,
    marked: bool,
    last_now: i64,
    progress: ProcessProgress,
    windows: BTreeMap<i64, bool>,
    completed: BTreeSet<i64>,
}
impl ProcessStore {
    pub fn open(root: &Path, now: i64, reserve: u64) -> Result<Self> {
        ensure!(now > 0 && now < i64::MAX - WINDOW, "PROCESS_START_CLOCK");
        fs::create_dir_all(root.join("windows"))?;
        let lock = AdvisoryFileLock::acquire(
            &root.join("writer.lock"),
            "wall process collector already running",
        )?;
        let mut store = Self {
            root: root.into(),
            _lock: lock,
            reserve,
            start: (now / WINDOW + 1) * WINDOW,
            frames: vec![],
            points: 0,
            buffer_bytes: 0,
            window_frames: 0,
            window_bytes: 0,
            chunks: vec![],
            tracked_visible: BTreeSet::new(),
            omitted_inactive: 0,
            barrier: None,
            marked: false,
            last_now: now,
            progress: ProcessProgress::default(),
            windows: BTreeMap::new(),
            completed: BTreeSet::new(),
        };
        for entry in fs::read_dir(root.join("windows"))? {
            let entry = entry?;
            ensure!(entry.file_type()?.is_dir(), "PROCESS_UNEXPECTED_ENTRY");
            let start: i64 = entry
                .file_name()
                .to_str()
                .context("PROCESS_WINDOW_NAME")?
                .parse()?;
            ensure!(
                start > 0 && start % WINDOW == 0 && start <= now,
                "PROCESS_WINDOW_IDENTITY"
            );
            if !entry.path().join("evidence.json").exists() {
                let interrupted = chunks::interrupted(&entry.path(), start)?;
                store.save(start, "evidence.json", interrupted)?;
            }
            let row = read_record(&entry.path().join("evidence.json"))?;
            ensure!(
                row["schema_version"] == PROTOCOL
                    && row["window_start_ms"] == start
                    && row["cutoff_ms"] == start + CUT
                    && row["actionable"] == false,
                "PROCESS_EVIDENCE_IDENTITY"
            );
            if !row["features"].is_null() {
                ensure!(
                    replay_matches_saved_features(&row, replay_window(&entry.path(), &row)?)?,
                    "PROCESS_REPLAY_MISMATCH"
                );
            } else if row.get("storage_protocol").is_some()
                || row.get("chunks").is_some()
                || entry.path().join("chunks").exists()
            {
                // A rejected window is still auditable evidence, not permission
                // to ignore a corrupt/missing chunk or unknown storage schema.
                // Legacy inline rejections historically were not deserialized:
                // retain that rule, including non-finite payloads stored as null.
                chunks::visit(&entry.path(), &row, |_| Ok(()))?;
            }
            store.count_evidence(start, &row);
            let pair = entry.path().join("pair.json");
            if pair.exists() {
                let p = read_record(&pair)?;
                ensure!(
                    p["schema_version"] == PROTOCOL
                        && p["window_start_ms"] == start
                        && p["evidence_sha256"] == row["record_sha256"]
                        && p["actionable"] == false,
                    "PROCESS_PAIR_IDENTITY"
                );
                if p["eligible"] == true {
                    let names = ["context.json", "depth.json", "settlement.json"];
                    ensure!(
                        p["source_files"] == json!(names),
                        "PROCESS_PAIR_SOURCE_FILES"
                    );
                    let parent = root
                        .parent()
                        .context("PROCESS_PAIR_PARENT")?
                        .join("windows")
                        .join(start.to_string());
                    for (i, name) in names.iter().enumerate() {
                        let original = read_record(&parent.join(name))?;
                        ensure!(
                            original["record_sha256"] == p["source_hashes"][i],
                            "PROCESS_PAIR_SOURCE_CHANGED"
                        );
                    }
                }
                store.count_pair(start, &p);
            }
        }
        Ok(store)
    }
    fn path(&self, start: i64, name: &str) -> PathBuf {
        self.root.join("windows").join(start.to_string()).join(name)
    }
    fn save(&self, start: i64, name: &str, mut row: Value) -> Result<Value> {
        let started = Instant::now();
        ensure!(
            available_space_bytes(&self.root)? >= self.reserve,
            "PROCESS_COLLECTION_LOW_DISK"
        );
        let seal_started = Instant::now();
        seal(&mut row)?;
        let seal_ms = seal_started.elapsed().as_secs_f64() * 1000.;
        let path = self.path(start, name);
        let serialize_started = Instant::now();
        let bytes = serde_json::to_vec(&row)?;
        ensure!(bytes.len() <= 64 * 1024 * 1024, "PROCESS_RECORD_TOO_LARGE");
        let serialize_ms = serialize_started.elapsed().as_secs_f64() * 1000.;
        let write_started = Instant::now();
        if path.exists() {
            ensure!(read_record(&path)? == row, "PROCESS_IMMUTABLE_CONFLICT");
        } else {
            atomic_file::write_bytes(
                &path,
                &bytes,
                WritePolicy::RejectExisting,
                Durability::FileAndParentSync,
            )?;
        }
        let write_ms = write_started.elapsed().as_secs_f64() * 1000.;
        let total_ms = started.elapsed().as_secs_f64() * 1000.;
        if total_ms >= 100. {
            tracing::warn!(
                event_code = "continuous.process.persist_slow",
                window_start_ms = start,
                record = name,
                bytes = bytes.len(),
                total_ms,
                seal_ms,
                serialize_ms,
                write_ms,
                "process evidence commit stages; write includes atomic publish, not fsync alone"
            );
        }
        Ok(row)
    }
    pub fn progress(&self) -> &ProcessProgress {
        &self.progress
    }
    pub(crate) fn window_starts(&self) -> BTreeSet<i64> {
        self.windows.keys().copied().collect()
    }
    pub fn mark_legacy(&mut self, start: i64) {
        if !self.windows.contains_key(&start) {
            self.progress.legacy_without_process += 1;
        }
    }
    pub fn ingest(&mut self, frames: Vec<ProcessFrame>, failed: bool, now: i64) -> Result<()> {
        ensure!(
            now >= self.last_now && now - self.last_now <= 86400000,
            "PROCESS_CLOCK_JUMP"
        );
        if failed && now >= self.start {
            self.barrier = Some("PROCESS_POLL_FAILED_OR_OVERFLOW".into());
        }
        for mut frame in frames {
            ensure!(
                frame.received_at_ms >= self.last_now && frame.received_at_ms <= now,
                "PROCESS_BATCH_CLOCK"
            );
            self.advance(frame.received_at_ms)?;
            if (self.start..=self.start + CUT).contains(&frame.received_at_ms) {
                // Retain visible walls and their terminal/pending observations.
                // Old retired walls cannot contribute a new same-wall delta.
                let before = frame.walls.len();
                frame.walls.retain(|w| {
                    if w.visible {
                        self.tracked_visible.insert(w.wall_id.clone());
                        true
                    } else if self.tracked_visible.contains(&w.wall_id) {
                        if w.attribution_complete {
                            self.tracked_visible.remove(&w.wall_id);
                        }
                        true
                    } else {
                        false
                    }
                });
                self.omitted_inactive += before - frame.walls.len();
                // retain() keeps the old allocation. Drop inactive capacity as
                // well, before the worker releases its in-flight reservation.
                frame.walls.shrink_to_fit();
                ensure!(
                    self.tracked_visible.len() <= 16384,
                    "PROCESS_TRACKED_IDENTITY_LIMIT"
                );
                if !self.marked {
                    self.save(self.start,"started.json",json!({"schema_version":PROTOCOL,"window_start_ms":self.start,"actionable":false}))?;
                    self.marked = true;
                }
                self.append_frame(frame)?;
            }
        }
        self.advance(now)?;
        self.last_now = now;
        Ok(())
    }
    fn advance(&mut self, now: i64) -> Result<()> {
        while now > self.start + CUT {
            let started = Instant::now();
            if !self.chunks.is_empty() {
                self.flush_pending()?;
            }
            let mut row = json!({"schema_version":PROTOCOL,"window_start_ms":self.start,"cutoff_ms":self.start+CUT,
                "selection":"VISIBLE_AND_OBSERVED_TERMINAL_WALLS","omitted_inactive_observations":self.omitted_inactive,
                "source_tier":"live_received_sampled_wall_process","complete_event_tape":false,
                "refill_latency_ms":null,"refill_latency_reason":"SAMPLED_SNAPSHOTS_DO_NOT_PROVE_EXACT_LATENCY",
                "frames":self.frames,"actionable":false});
            if !self.chunks.is_empty() {
                chunks::set_manifest(&mut row, &self.chunks);
            }
            // Storage integrity errors stop the sidecar; semantic quality
            // failures become explicit rejected windows. Never conflate them.
            let mut projector = projection::SegmentedProjector::new(self.start);
            let mut source_diagnostics = ProcessSourceDiagnostics::default();
            chunks::visit(&self.path(self.start, ""), &row, |frame| {
                source_diagnostics.observe(&frame);
                projector.push(frame);
                Ok(())
            })?;
            let result = match &self.barrier {
                Some(reason) => Err(anyhow::anyhow!(reason.clone())),
                None => projector.finish(),
            };
            let project_ms = started.elapsed().as_secs_f64() * 1000.;
            let construct_started = Instant::now();
            row["features"] = json!(result.as_ref().ok());
            row["source_diagnostics"] = json!(source_diagnostics);
            row["rejection"] = json!(result.as_ref().err().map(ToString::to_string));
            let construct_ms = construct_started.elapsed().as_secs_f64() * 1000.;
            let row = self.save(self.start, "evidence.json", row)?;
            self.count_evidence(self.start, &row);
            tracing::info!(event_code="continuous.process.window",window_start_ms=self.start,eligible=result.is_ok(),
                project_ms,construct_ms,total_ms=started.elapsed().as_secs_f64()*1000.,
                source_diagnostics=%json!(source_diagnostics),
                rejection=?result.as_ref().err().map(ToString::to_string),"sampled wall process evidence committed");
            self.start += WINDOW;
            self.frames.clear();
            self.points = 0;
            self.buffer_bytes = 0;
            self.window_frames = 0;
            self.window_bytes = 0;
            self.chunks.clear();
            self.tracked_visible.clear();
            self.omitted_inactive = 0;
            self.barrier = None;
            self.marked = false;
        }
        Ok(())
    }
    fn count_evidence(&mut self, start: i64, row: &Value) {
        let ok = row["features"].is_object();
        self.windows.insert(start, ok);
        if ok {
            self.progress.loaded += 1;
            self.progress.pending += 1;
        } else {
            self.progress.rejected += 1;
            self.progress.latest_reason = row["rejection"].as_str().map(str::to_owned);
            self.progress.latest_source_diagnostics = row
                .get("source_diagnostics")
                .and_then(|value| serde_json::from_value(value.clone()).ok());
        }
    }
    fn count_pair(&mut self, start: i64, row: &Value) {
        self.completed.insert(start);
        self.progress.pending = self.progress.pending.saturating_sub(1);
        if row["eligible"] == true {
            self.progress.paired += 1;
        } else {
            self.progress.pair_rejected += 1;
            self.progress.latest_reason = row["rejection"].as_str().map(str::to_owned);
            // A settlement/pair failure is not the previous window's source failure.
            self.progress.latest_source_diagnostics = None;
        }
    }
    pub fn pair_available(&mut self, continuous_root: &Path, now: i64) -> Result<()> {
        let starts: Vec<_> = self
            .windows
            .iter()
            .filter(|(s, ok)| **ok && !self.completed.contains(s))
            .map(|(s, _)| *s)
            .collect();
        for start in starts {
            let parent = continuous_root.join("windows").join(start.to_string());
            let names = ["context.json", "depth.json", "settlement.json"];
            if names.iter().any(|n| !parent.join(n).exists()) && now <= start + WINDOW + 60000 {
                continue;
            }
            // A queued ingestion watermark may precede an already-written label.
            // Defer it, rather than permanently rejecting a valid future pairing.
            // Feature causality still uses the immutable T0..M3 cut above.
            let settlement_path = parent.join("settlement.json");
            if settlement_path.exists()
                && read_record(&settlement_path)?["settlement"]["recorded_at_ms"]
                    .as_i64()
                    .is_some_and(|recorded| recorded > now)
            {
                continue;
            }
            let evidence = read_record(&self.path(start, "evidence.json"))?;
            if evidence.get("storage_protocol").is_some() {
                ensure!(
                    replay_matches_saved_features(
                        &evidence,
                        replay_window(&self.path(start, ""), &evidence)?,
                    )?,
                    "PROCESS_REPLAY_MISMATCH"
                );
            }
            let mut sources = Vec::new();
            let outcome = (|| -> Result<Value> {
                for name in names {
                    sources.push(
                        read_record(&parent.join(name))
                            .with_context(|| format!("PROCESS_PAIR_MISSING_OR_INVALID:{name}"))?,
                    );
                }
                let (c, d, s) = (&sources[0], &sources[1], &sources[2]);
                ensure!(
                    sources.iter().all(|p| p["window_start_ms"] == start
                        && p["actionable"] == false
                        && p["schema_version"]
                            == crate::continuous_depth_collection::LOCAL_CLOCK_PROTOCOL),
                    "PROCESS_PAIR_WINDOW_IDENTITY"
                );
                ensure!(
                    c["joint_eligible"] == true
                        && c["source_matches"] == true
                        && c["context_rejection"].is_null()
                        && s["paired_eligible"] == true,
                    "PROCESS_PAIR_BASE_OR_DEPTH_REJECTED"
                );
                ensure!(
                    c["prediction"]["source_run_id"] == evidence["features"]["source_run_id"]
                        && d["source_run_id"] == evidence["features"]["source_run_id"],
                    "PROCESS_PAIR_SOURCE_MISMATCH"
                );
                ensure!(
                    c["prediction"]["event_id"].is_string()
                        && c["prediction"]["event_id"] == s["settlement"]["event_id"]
                        && s["settlement"]["target_settlement_ms"] == start + WINDOW
                        && s["settlement"]["recorded_at_ms"]
                            .as_i64()
                            .is_some_and(|t| t >= start + WINDOW && t <= now),
                    "PROCESS_PAIR_LABEL_IDENTITY"
                );
                ensure!(
                    s["settlement"]["flat"] == false
                        && s["settlement"]["settled_up"].is_boolean()
                        && s["settlement"]["unavailable_reason"].is_null()
                        && s["settlement"]["price"]
                            .as_f64()
                            .is_some_and(|p| p.is_finite() && p > 0.),
                    "PROCESS_PAIR_FLAT_OR_UNAVAILABLE"
                );
                ensure!(
                    c["prediction"]["interactive_probability"]
                        .as_f64()
                        .is_some_and(|p| p.is_finite() && (0.0..=1.0).contains(&p))
                        && c["context"].as_array().is_some_and(|a| a.len() == 99
                            && a.iter().all(|v| v.as_f64().is_some_and(f64::is_finite)))
                        && d["features"].as_array().is_some_and(|a| a.len() == 19
                            && a.iter().all(|v| v.as_f64().is_some_and(f64::is_finite))),
                    "PROCESS_PAIR_FEATURE_CONTRACT"
                );
                Ok(
                    json!({"base":c["prediction"]["interactive_probability"],"context":c["context"],"depth":d["features"],
                    "process":evidence["features"],"target_ms":start+WINDOW,"actual_up":s["settlement"]["settled_up"]}),
                )
            })();
            let hashes: Vec<_> = sources.iter().map(|r| r["record_sha256"].clone()).collect();
            let row = json!({"schema_version":PROTOCOL,"window_start_ms":start,"evidence_sha256":evidence["record_sha256"],
                "source_files":names,"source_hashes":hashes,"eligible":outcome.is_ok(),"dataset":outcome.as_ref().ok(),
                "rejection":outcome.as_ref().err().map(ToString::to_string),"actionable":false});
            let row = self.save(start, "pair.json", row)?;
            self.count_pair(start, &row);
        }
        Ok(())
    }
}
fn read_record(path: &Path) -> Result<Value> {
    ensure!(
        fs::metadata(path)?.len() <= 64 * 1024 * 1024,
        "PROCESS_RECORD_TOO_LARGE"
    );
    let row: Value = atomic_json::read(path)?;
    check_seal(&row)?;
    Ok(row)
}
