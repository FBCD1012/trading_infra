use std::{
    collections::{BTreeMap, BTreeSet},
    fs::{self, OpenOptions},
    io::Write,
    path::{Path, PathBuf},
    time::{Duration, SystemTime},
};

use anyhow::Context;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use crate::config::{
    FrozenMicrostructureCandidateConfig, MicrostructureFreezeConfig,
    MicrostructureFreezeRejectionConfig, MicrostructureFreezeThresholdConfig,
};
use crate::event_contract::{SETTLEMENT_HORIZON_SECS, STANDARD_WIN_R};

pub const FREEZE_STATE_SCHEMA_VERSION: &str = "microstructure-freeze.v3";
const BOOTSTRAP_ITERATIONS: usize = 1_000;
const FREEZE_LOCK_STALE_AFTER: Duration = Duration::from_secs(30 * 60);

#[derive(Debug)]
pub struct FreezeStateLock {
    path: PathBuf,
}

impl Drop for FreezeStateLock {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CandidateSignature {
    pub schema_version: String,
    pub feature_version: String,
    pub cluster_gap_sec: u64,
    pub flow_state: String,
    pub cvd_trend: String,
    pub depth_pressure: String,
    pub trade_side: String,
    pub vp_10m_position: String,
    pub market_session: String,
    pub volatility_bucket: String,
    pub horizon_sec: u64,
    pub payout_r: f64,
}

impl CandidateSignature {
    pub fn from_config(candidate: &FrozenMicrostructureCandidateConfig) -> anyhow::Result<Self> {
        Ok(Self {
            schema_version: candidate.schema_version.clone(),
            feature_version: candidate.feature_version.clone(),
            cluster_gap_sec: candidate.cluster_gap_sec,
            flow_state: candidate.flow_state.clone(),
            cvd_trend: candidate.cvd_trend.clone(),
            depth_pressure: candidate.depth_pressure.clone(),
            trade_side: candidate.trade_side.clone(),
            vp_10m_position: candidate.vp_10m_position.clone(),
            market_session: canonical_market_session(&candidate.market_session)?,
            volatility_bucket: canonical_volatility_bucket(&candidate.volatility_bucket)?,
            horizon_sec: SETTLEMENT_HORIZON_SECS,
            payout_r: STANDARD_WIN_R,
        })
    }

    pub fn canonical(&self) -> String {
        format!(
            "{}|{}|{}|{}|{}|{}|{}|{}|{}|{}|{}|{:.8}",
            self.schema_version,
            self.feature_version,
            self.cluster_gap_sec,
            self.flow_state,
            self.cvd_trend,
            self.depth_pressure,
            self.trade_side,
            self.vp_10m_position,
            self.market_session,
            self.volatility_bucket,
            self.horizon_sec,
            self.payout_r
        )
    }

    pub fn condition_hash(&self) -> String {
        stable_hash(&self.canonical())
    }

    fn family_hash(&self) -> String {
        stable_hash(&format!(
            "{}|{}|{}|{}|{}|{}|{}|{}|{}|{:.8}",
            self.schema_version,
            self.feature_version,
            self.cluster_gap_sec,
            self.flow_state,
            self.cvd_trend,
            self.depth_pressure,
            self.trade_side,
            self.vp_10m_position,
            self.horizon_sec,
            self.payout_r
        ))
    }
}

fn stable_hash(value: &str) -> String {
    let mut hash = 0xcbf2_9ce4_8422_2325_u64;
    for byte in value.as_bytes() {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    format!("{hash:016x}")
}

fn canonical_market_session(value: &str) -> anyhow::Result<String> {
    match value.trim().to_ascii_lowercase().as_str() {
        "asia" => Ok("Asia".to_string()),
        "europe" => Ok("Europe".to_string()),
        "us" => Ok("US".to_string()),
        _ => anyhow::bail!("invalid market_session `{value}`; expected Asia, Europe, or US"),
    }
}

fn canonical_volatility_bucket(value: &str) -> anyhow::Result<String> {
    match value.trim().to_ascii_lowercase().as_str() {
        "low" => Ok("Low".to_string()),
        "medium" => Ok("Medium".to_string()),
        "high" => Ok("High".to_string()),
        _ => anyhow::bail!("invalid volatility_bucket `{value}`; expected Low, Medium, or High"),
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FreezeBlockEvidence {
    pub block_start_ms: i64,
    pub samples: usize,
    pub wins: usize,
    pub condition_payoff_sum_r: f64,
    pub edge_sum_r: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FreezeWindowMetric {
    pub signature: CandidateSignature,
    pub samples: usize,
    pub wins: usize,
    pub distinct_10m_blocks: usize,
    pub condition_ev_r: f64,
    pub baseline_ev_r: f64,
    pub edge_vs_baseline_r: f64,
    pub condition_ev_ci_lower_r: f64,
    pub edge_ci_lower_r: f64,
    pub blocks: Vec<FreezeBlockEvidence>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FreezeWindowUpdate {
    pub window_id: String,
    pub window_start_ms: i64,
    pub window_end_ms: i64,
    pub finalized_at_ms: i64,
    pub metrics: Vec<FreezeWindowMetric>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct FreezeAggregate {
    pub observed_windows: usize,
    pub active_windows: usize,
    pub positive_ev_windows: usize,
    pub positive_edge_windows: usize,
    pub samples: usize,
    pub wins: usize,
    pub distinct_10m_blocks: usize,
    pub weighted_condition_ev_sum: f64,
    pub weighted_baseline_ev_sum: f64,
    pub condition_ev_ci_lower_r: Option<f64>,
    pub condition_ev_ci_upper_r: Option<f64>,
    pub edge_ci_lower_r: Option<f64>,
    pub edge_ci_upper_r: Option<f64>,
    pub blocks: BTreeMap<i64, FreezeBlockEvidence>,
}

impl FreezeAggregate {
    pub fn condition_ev_r(&self) -> f64 {
        weighted_mean(self.weighted_condition_ev_sum, self.samples)
    }

    pub fn baseline_ev_r(&self) -> f64 {
        weighted_mean(self.weighted_baseline_ev_sum, self.samples)
    }

    pub fn edge_vs_baseline_r(&self) -> f64 {
        self.condition_ev_r() - self.baseline_ev_r()
    }

    pub fn win_rate(&self) -> f64 {
        weighted_mean(self.wins as f64, self.samples)
    }

    pub fn positive_ev_window_ratio(&self) -> f64 {
        weighted_mean(self.positive_ev_windows as f64, self.active_windows)
    }

    pub fn positive_edge_window_ratio(&self) -> f64 {
        weighted_mean(self.positive_edge_windows as f64, self.active_windows)
    }

    fn observe_window(&mut self, metric: Option<&FreezeWindowMetric>) {
        self.observed_windows += 1;
        let Some(metric) = metric else {
            return;
        };
        self.active_windows += 1;
        self.positive_ev_windows += usize::from(metric.condition_ev_r > 0.0);
        self.positive_edge_windows += usize::from(metric.edge_vs_baseline_r > 0.0);
        self.samples += metric.samples;
        self.wins += metric.wins;
        self.distinct_10m_blocks += metric.distinct_10m_blocks;
        self.weighted_condition_ev_sum += metric.condition_ev_r * metric.samples as f64;
        self.weighted_baseline_ev_sum += metric.baseline_ev_r * metric.samples as f64;
        for block in &metric.blocks {
            let aggregate =
                self.blocks
                    .entry(block.block_start_ms)
                    .or_insert_with(|| FreezeBlockEvidence {
                        block_start_ms: block.block_start_ms,
                        samples: 0,
                        wins: 0,
                        condition_payoff_sum_r: 0.0,
                        edge_sum_r: 0.0,
                    });
            aggregate.samples += block.samples;
            aggregate.wins += block.wins;
            aggregate.condition_payoff_sum_r += block.condition_payoff_sum_r;
            aggregate.edge_sum_r += block.edge_sum_r;
        }
        self.distinct_10m_blocks = self.blocks.len();
        self.recompute_confidence_intervals();
    }

    fn recompute_confidence_intervals(&mut self) {
        let condition_block_means = self
            .blocks
            .values()
            .filter(|block| block.samples > 0)
            .map(|block| block.condition_payoff_sum_r / block.samples as f64)
            .collect::<Vec<_>>();
        let edge_block_means = self
            .blocks
            .values()
            .filter(|block| block.samples > 0)
            .map(|block| block.edge_sum_r / block.samples as f64)
            .collect::<Vec<_>>();
        let (condition_lower, condition_upper) = bootstrap_mean_ci(&condition_block_means);
        let (edge_lower, edge_upper) = bootstrap_mean_ci(&edge_block_means);
        self.condition_ev_ci_lower_r = condition_lower;
        self.condition_ev_ci_upper_r = condition_upper;
        self.edge_ci_lower_r = edge_lower;
        self.edge_ci_upper_r = edge_upper;
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CandidateValidationWindow {
    pub window_id: String,
    pub window_start_ms: i64,
    pub window_end_ms: i64,
    pub metric: Option<FreezeWindowMetric>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum FrozenCandidateSource {
    Configured,
    Automatic,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum FrozenCandidateStatus {
    FrozenValidating,
    QualifiedForReview,
    RejectedByEvidence,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FrozenCandidateState {
    pub id: String,
    pub version: u32,
    pub condition_hash: String,
    pub signature: CandidateSignature,
    pub source: FrozenCandidateSource,
    pub frozen_at_ms: i64,
    pub status: FrozenCandidateStatus,
    pub discovery_at_freeze: FreezeAggregate,
    pub validation: FreezeAggregate,
    pub validation_windows: Vec<CandidateValidationWindow>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DiscoveryCandidateState {
    pub condition_hash: String,
    pub signature: CandidateSignature,
    pub aggregate: FreezeAggregate,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ProcessedFreezeWindow {
    pub window_start_ms: i64,
    pub window_end_ms: i64,
    pub finalized_at_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MicrostructureFreezeState {
    pub schema_version: String,
    pub updated_at_ms: i64,
    pub processed_windows: BTreeMap<String, ProcessedFreezeWindow>,
    pub discoveries: BTreeMap<String, DiscoveryCandidateState>,
    pub candidates: BTreeMap<String, FrozenCandidateState>,
}

impl Default for MicrostructureFreezeState {
    fn default() -> Self {
        Self {
            schema_version: FREEZE_STATE_SCHEMA_VERSION.to_string(),
            updated_at_ms: 0,
            processed_windows: BTreeMap::new(),
            discoveries: BTreeMap::new(),
            candidates: BTreeMap::new(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FreezeUpdateReport {
    pub window_id: String,
    pub duplicate_window: bool,
    pub newly_frozen: Vec<String>,
    pub candidate_count: usize,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FrozenValidationReport {
    pub schema_version: String,
    pub generated_at_ms: i64,
    pub window: FreezeWindowUpdate,
    pub update: FreezeUpdateReport,
    pub state: FrozenValidationStateSummary,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FreezeAggregateSummary {
    pub observed_windows: usize,
    pub active_windows: usize,
    pub samples: usize,
    pub wins: usize,
    pub distinct_10m_blocks: usize,
    pub condition_ev_r: f64,
    pub baseline_ev_r: f64,
    pub edge_vs_baseline_r: f64,
    pub positive_ev_window_ratio: f64,
    pub positive_edge_window_ratio: f64,
    pub condition_ev_ci_lower_r: Option<f64>,
    pub condition_ev_ci_upper_r: Option<f64>,
    pub edge_ci_lower_r: Option<f64>,
    pub edge_ci_upper_r: Option<f64>,
}

impl From<&FreezeAggregate> for FreezeAggregateSummary {
    fn from(aggregate: &FreezeAggregate) -> Self {
        Self {
            observed_windows: aggregate.observed_windows,
            active_windows: aggregate.active_windows,
            samples: aggregate.samples,
            wins: aggregate.wins,
            distinct_10m_blocks: aggregate.distinct_10m_blocks,
            condition_ev_r: aggregate.condition_ev_r(),
            baseline_ev_r: aggregate.baseline_ev_r(),
            edge_vs_baseline_r: aggregate.edge_vs_baseline_r(),
            positive_ev_window_ratio: aggregate.positive_ev_window_ratio(),
            positive_edge_window_ratio: aggregate.positive_edge_window_ratio(),
            condition_ev_ci_lower_r: aggregate.condition_ev_ci_lower_r,
            condition_ev_ci_upper_r: aggregate.condition_ev_ci_upper_r,
            edge_ci_lower_r: aggregate.edge_ci_lower_r,
            edge_ci_upper_r: aggregate.edge_ci_upper_r,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FrozenCandidateReportSummary {
    pub id: String,
    pub version: u32,
    pub condition_hash: String,
    pub signature: CandidateSignature,
    pub source: FrozenCandidateSource,
    pub frozen_at_ms: i64,
    pub status: FrozenCandidateStatus,
    pub discovery_at_freeze: FreezeAggregateSummary,
    pub validation: FreezeAggregateSummary,
    pub validation_window_count: usize,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FrozenValidationStateSummary {
    pub schema_version: String,
    pub updated_at_ms: i64,
    pub processed_window_count: usize,
    pub discovery_count: usize,
    pub candidates: Vec<FrozenCandidateReportSummary>,
}

impl FrozenValidationStateSummary {
    pub fn from_state(state: &MicrostructureFreezeState) -> Self {
        Self {
            schema_version: state.schema_version.clone(),
            updated_at_ms: state.updated_at_ms,
            processed_window_count: state.processed_windows.len(),
            discovery_count: state.discoveries.len(),
            candidates: state
                .candidates
                .values()
                .map(|candidate| FrozenCandidateReportSummary {
                    id: candidate.id.clone(),
                    version: candidate.version,
                    condition_hash: candidate.condition_hash.clone(),
                    signature: candidate.signature.clone(),
                    source: candidate.source,
                    frozen_at_ms: candidate.frozen_at_ms,
                    status: candidate.status,
                    discovery_at_freeze: (&candidate.discovery_at_freeze).into(),
                    validation: (&candidate.validation).into(),
                    validation_window_count: candidate.validation_windows.len(),
                })
                .collect(),
        }
    }
}

pub fn load_freeze_state(path: &Path) -> anyhow::Result<MicrostructureFreezeState> {
    if !path.exists() {
        return Ok(MicrostructureFreezeState::default());
    }
    let bytes = fs::read(path)
        .with_context(|| format!("failed to read freeze state {}", path.display()))?;
    let envelope: serde_json::Value = serde_json::from_slice(&bytes)
        .with_context(|| format!("failed to parse freeze state {}", path.display()))?;
    let schema_version = envelope
        .get("schema_version")
        .and_then(serde_json::Value::as_str)
        .unwrap_or("missing");
    anyhow::ensure!(
        schema_version == FREEZE_STATE_SCHEMA_VERSION,
        "unsupported freeze state schema `{}` in {}",
        schema_version,
        path.display()
    );
    let state: MicrostructureFreezeState = serde_json::from_value(envelope)
        .with_context(|| format!("failed to decode freeze state {}", path.display()))?;
    Ok(state)
}

pub fn acquire_freeze_state_lock(state_path: &Path) -> anyhow::Result<FreezeStateLock> {
    if let Some(parent) = state_path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
    {
        fs::create_dir_all(parent)
            .with_context(|| format!("failed to create {}", parent.display()))?;
    }
    let lock_path = state_path.with_file_name(format!(
        "{}.lock",
        state_path
            .file_name()
            .and_then(|value| value.to_str())
            .unwrap_or("freeze-state.json")
    ));

    for _ in 0..2 {
        match OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&lock_path)
        {
            Ok(mut file) => {
                writeln!(
                    file,
                    "pid={} acquired_at_ms={}",
                    std::process::id(),
                    Utc::now().timestamp_millis()
                )
                .with_context(|| format!("failed to write {}", lock_path.display()))?;
                file.sync_all()
                    .with_context(|| format!("failed to sync {}", lock_path.display()))?;
                return Ok(FreezeStateLock { path: lock_path });
            }
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
                let stale = fs::metadata(&lock_path)
                    .and_then(|metadata| metadata.modified())
                    .ok()
                    .and_then(|modified| SystemTime::now().duration_since(modified).ok())
                    .is_some_and(|age| age > FREEZE_LOCK_STALE_AFTER);
                if stale {
                    fs::remove_file(&lock_path).with_context(|| {
                        format!("failed to remove stale freeze lock {}", lock_path.display())
                    })?;
                    continue;
                }
                anyhow::bail!("freeze state {} is already locked", state_path.display());
            }
            Err(error) => {
                return Err(error).with_context(|| {
                    format!("failed to lock freeze state {}", state_path.display())
                });
            }
        }
    }
    anyhow::bail!(
        "failed to acquire freeze state lock {}",
        lock_path.display()
    )
}

pub fn persist_freeze_state_atomic(
    path: &Path,
    state: &MicrostructureFreezeState,
) -> anyhow::Result<()> {
    anyhow::ensure!(
        state.schema_version == FREEZE_STATE_SCHEMA_VERSION,
        "refusing to persist unsupported freeze state schema `{}`",
        state.schema_version
    );
    persist_json_atomic(path, state)
}

pub fn persist_frozen_validation_report_atomic(
    path: &Path,
    report: &FrozenValidationReport,
) -> anyhow::Result<()> {
    persist_json_atomic(path, report)
}

fn persist_json_atomic<T: Serialize>(path: &Path, value: &T) -> anyhow::Result<()> {
    crate::storage::atomic_json::write_pretty_durable(path, value)
}

pub fn apply_freeze_window(
    state: &mut MicrostructureFreezeState,
    config: &MicrostructureFreezeConfig,
    update: &FreezeWindowUpdate,
) -> anyhow::Result<FreezeUpdateReport> {
    anyhow::ensure!(
        !config.auto_register_paper && !config.auto_register_live,
        "automatic Paper or Live registration is forbidden"
    );
    anyhow::ensure!(
        update.window_end_ms > update.window_start_ms,
        "freeze window end must be after start"
    );
    anyhow::ensure!(
        config.max_active_contexts_per_family > 0,
        "max_active_contexts_per_family must be greater than zero"
    );
    ensure_configured_candidates(state, config, update.window_end_ms)?;

    if let Some(processed) = state.processed_windows.get(&update.window_id) {
        anyhow::ensure!(
            processed.window_start_ms == update.window_start_ms
                && processed.window_end_ms == update.window_end_ms,
            "processed freeze window `{}` changed boundaries from [{}..{}) to [{}..{})",
            update.window_id,
            processed.window_start_ms,
            processed.window_end_ms,
            update.window_start_ms,
            update.window_end_ms,
        );
        return Ok(FreezeUpdateReport {
            window_id: update.window_id.clone(),
            duplicate_window: true,
            newly_frozen: Vec::new(),
            candidate_count: state.candidates.len(),
        });
    }

    for metric in &update.metrics {
        let condition_hash = metric.signature.condition_hash();
        let discovery = state
            .discoveries
            .entry(condition_hash.clone())
            .or_insert_with(|| DiscoveryCandidateState {
                condition_hash,
                signature: metric.signature.clone(),
                aggregate: FreezeAggregate::default(),
            });
        discovery.aggregate.observe_window(Some(metric));
    }

    for candidate in state.candidates.values_mut() {
        if update.window_start_ms < candidate.frozen_at_ms {
            continue;
        }
        let metric = update
            .metrics
            .iter()
            .find(|metric| metric.signature.condition_hash() == candidate.condition_hash)
            .cloned();
        candidate.validation.observe_window(metric.as_ref());
        candidate
            .validation_windows
            .push(CandidateValidationWindow {
                window_id: update.window_id.clone(),
                window_start_ms: update.window_start_ms,
                window_end_ms: update.window_end_ms,
                metric,
            });
        if candidate.status == FrozenCandidateStatus::FrozenValidating
            && thresholds_pass(&candidate.validation, &config.review)
        {
            candidate.status = FrozenCandidateStatus::QualifiedForReview;
        } else if candidate.status == FrozenCandidateStatus::FrozenValidating
            && rejection_pass(&candidate.validation, &config.rejection)
        {
            candidate.status = FrozenCandidateStatus::RejectedByEvidence;
        }
    }

    let frozen_hashes = state
        .candidates
        .values()
        .map(|candidate| candidate.condition_hash.clone())
        .collect::<BTreeSet<_>>();
    let active_candidates = state
        .candidates
        .values()
        .filter(|candidate| candidate.status != FrozenCandidateStatus::RejectedByEvidence)
        .count();
    let available_slots = config
        .max_active_candidates
        .saturating_sub(active_candidates);
    let mut nominations = state
        .discoveries
        .values()
        .filter(|discovery| !frozen_hashes.contains(&discovery.condition_hash))
        .filter(|discovery| discovery.signature.flow_state != "Unavailable")
        .filter(|discovery| thresholds_pass(&discovery.aggregate, &config.nomination))
        .cloned()
        .collect::<Vec<_>>();
    nominations.sort_by(|left, right| {
        right
            .aggregate
            .edge_ci_lower_r
            .unwrap_or(f64::NEG_INFINITY)
            .total_cmp(&left.aggregate.edge_ci_lower_r.unwrap_or(f64::NEG_INFINITY))
            .then_with(|| {
                right
                    .aggregate
                    .edge_vs_baseline_r()
                    .total_cmp(&left.aggregate.edge_vs_baseline_r())
            })
            .then_with(|| {
                right
                    .aggregate
                    .positive_edge_window_ratio()
                    .total_cmp(&left.aggregate.positive_edge_window_ratio())
            })
            .then_with(|| right.aggregate.samples.cmp(&left.aggregate.samples))
            .then_with(|| left.condition_hash.cmp(&right.condition_hash))
    });
    let mut active_family_counts = BTreeMap::<String, usize>::new();
    for candidate in state
        .candidates
        .values()
        .filter(|candidate| candidate.status != FrozenCandidateStatus::RejectedByEvidence)
    {
        *active_family_counts
            .entry(candidate.signature.family_hash())
            .or_default() += 1;
    }
    let mut selected = Vec::with_capacity(available_slots);
    for discovery in nominations {
        if selected.len() >= available_slots {
            break;
        }
        let family_hash = discovery.signature.family_hash();
        let family_count = active_family_counts.entry(family_hash).or_default();
        if *family_count >= config.max_active_contexts_per_family {
            continue;
        }
        *family_count += 1;
        selected.push(discovery);
    }
    let mut newly_frozen = Vec::with_capacity(selected.len());
    for discovery in selected {
        let id = format!(
            "MS-AUTO-{}",
            discovery.condition_hash[..12].to_ascii_uppercase()
        );
        state.candidates.insert(
            id.clone(),
            FrozenCandidateState {
                id: id.clone(),
                version: 1,
                condition_hash: discovery.condition_hash,
                signature: discovery.signature,
                source: FrozenCandidateSource::Automatic,
                frozen_at_ms: update.window_end_ms,
                status: FrozenCandidateStatus::FrozenValidating,
                discovery_at_freeze: discovery.aggregate,
                validation: FreezeAggregate::default(),
                validation_windows: Vec::new(),
            },
        );
        newly_frozen.push(id);
    }

    state.processed_windows.insert(
        update.window_id.clone(),
        ProcessedFreezeWindow {
            window_start_ms: update.window_start_ms,
            window_end_ms: update.window_end_ms,
            finalized_at_ms: update.finalized_at_ms,
        },
    );
    state.updated_at_ms = update.finalized_at_ms;
    Ok(FreezeUpdateReport {
        window_id: update.window_id.clone(),
        duplicate_window: false,
        newly_frozen,
        candidate_count: state.candidates.len(),
    })
}

fn ensure_configured_candidates(
    state: &mut MicrostructureFreezeState,
    config: &MicrostructureFreezeConfig,
    fallback_frozen_at_ms: i64,
) -> anyhow::Result<()> {
    for configured in &config.candidates {
        let signature = CandidateSignature::from_config(configured)?;
        let condition_hash = signature.condition_hash();
        let frozen_at_ms = configured
            .frozen_at
            .as_deref()
            .map(parse_time_ms)
            .transpose()?
            .unwrap_or(fallback_frozen_at_ms);
        if let Some(existing) = state.candidates.get(&configured.id) {
            anyhow::ensure!(
                existing.version == configured.version,
                "immutable candidate version changed for {}",
                configured.id
            );
            anyhow::ensure!(
                existing.condition_hash == condition_hash,
                "immutable candidate signature changed for {}",
                configured.id
            );
            anyhow::ensure!(
                existing.frozen_at_ms == frozen_at_ms,
                "immutable candidate freeze boundary changed for {}",
                configured.id
            );
            continue;
        }
        anyhow::ensure!(
            !state
                .candidates
                .values()
                .any(|candidate| candidate.condition_hash == condition_hash),
            "candidate signature already frozen under another id"
        );
        state.candidates.insert(
            configured.id.clone(),
            FrozenCandidateState {
                id: configured.id.clone(),
                version: configured.version,
                condition_hash,
                signature,
                source: FrozenCandidateSource::Configured,
                frozen_at_ms,
                status: FrozenCandidateStatus::FrozenValidating,
                discovery_at_freeze: FreezeAggregate::default(),
                validation: FreezeAggregate::default(),
                validation_windows: Vec::new(),
            },
        );
    }
    Ok(())
}

fn thresholds_pass(
    aggregate: &FreezeAggregate,
    thresholds: &MicrostructureFreezeThresholdConfig,
) -> bool {
    aggregate.active_windows >= thresholds.min_windows
        && aggregate.distinct_10m_blocks >= thresholds.min_blocks
        && aggregate.samples >= thresholds.min_samples
        && aggregate.positive_ev_window_ratio() >= thresholds.min_positive_ev_window_ratio
        && aggregate.positive_edge_window_ratio() >= thresholds.min_positive_edge_window_ratio
        && aggregate.condition_ev_r() > thresholds.min_condition_ev_r
        && aggregate.edge_vs_baseline_r() > thresholds.min_edge_vs_baseline_r
        && (!thresholds.require_positive_ci_lower
            || (aggregate
                .condition_ev_ci_lower_r
                .is_some_and(|value| value > 0.0)
                && aggregate.edge_ci_lower_r.is_some_and(|value| value > 0.0)))
}

fn rejection_pass(
    aggregate: &FreezeAggregate,
    rejection: &MicrostructureFreezeRejectionConfig,
) -> bool {
    rejection.enabled
        && aggregate.observed_windows >= rejection.min_observed_windows
        && (aggregate
            .edge_ci_upper_r
            .is_some_and(|value| value <= rejection.max_edge_ci_upper_r)
            || (aggregate.edge_vs_baseline_r() <= rejection.max_edge_vs_baseline_r
                && aggregate.positive_edge_window_ratio()
                    <= rejection.max_positive_edge_window_ratio))
}

fn parse_time_ms(value: &str) -> anyhow::Result<i64> {
    DateTime::parse_from_rfc3339(value)
        .with_context(|| format!("invalid frozen_at `{value}`"))
        .map(|value| value.with_timezone(&Utc).timestamp_millis())
}

fn weighted_mean(sum: f64, count: usize) -> f64 {
    if count == 0 { 0.0 } else { sum / count as f64 }
}

fn bootstrap_mean_ci(values: &[f64]) -> (Option<f64>, Option<f64>) {
    if values.is_empty() {
        return (None, None);
    }
    if values.len() == 1 {
        return (Some(values[0]), Some(values[0]));
    }

    let mut state = 0x9E37_79B9_7F4A_7C15_u64 ^ values.len() as u64;
    let mut estimates = Vec::with_capacity(BOOTSTRAP_ITERATIONS);
    for _ in 0..BOOTSTRAP_ITERATIONS {
        let mut sum = 0.0;
        for _ in 0..values.len() {
            state ^= state >> 12;
            state ^= state << 25;
            state ^= state >> 27;
            let random = state.wrapping_mul(2_685_821_657_736_338_717);
            sum += values[((random >> 32) as usize) % values.len()];
        }
        estimates.push(sum / values.len() as f64);
    }
    estimates.sort_by(f64::total_cmp);
    let lower_index = ((BOOTSTRAP_ITERATIONS as f64) * 0.025).floor() as usize;
    let upper_index = (((BOOTSTRAP_ITERATIONS as f64) * 0.975).ceil() as usize)
        .saturating_sub(1)
        .min(estimates.len() - 1);
    (Some(estimates[lower_index]), Some(estimates[upper_index]))
}
