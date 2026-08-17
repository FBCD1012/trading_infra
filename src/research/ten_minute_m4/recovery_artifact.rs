use std::{
    collections::{BTreeMap, BTreeSet},
    fs::{self, File},
    io::{BufRead, BufReader, BufWriter, Read, Write},
    path::{Path, PathBuf},
};

use anyhow::{Context, ensure};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::{
    research::ten_minute_m2::{
        FrozenM2ProbabilityModel, M2Candidate, M2DatasetConfig, M2Phase, build_m2_dataset,
        load_m2_model,
    },
    storage::csv::{escape_field, parse_line},
};

use super::{
    M4RecoveredFeatures, M4RecoveryInputRow, M4RecoveryLedger, M4RecoveryMethod, M4RecoveryQuality,
    build_recovery_ledger, recover_frozen_probability_features,
};

pub const M4_RECOVERY_MANIFEST_FILE: &str = "m4_recovery_manifest_v2.json";
pub const M4_RECOVERY_LEDGER_FILE: &str = "m4_recovery_ledger_v2.csv";
pub const M4_RECOVERY_LEDGER_JSON_FILE: &str = "m4_recovery_ledger_v2.json";
pub const M4_RECOVERY_AUDIT_FILE: &str = "m4_recovery_audit_v2.json";
const M4_RECOVERY_MANIFEST_SCHEMA: &str = "ten-minute-m4-recovery-manifest.v2";
const SNAPSHOT_DIR: &str = "m4_recovery_source_snapshot";
const LEDGER_HEADER: &str = "event_cluster_id,phase,observation_time_ms,target_settlement_ms,actual_up,quality,method,source_ids_json,model_version,z_remaining,price_change_60s_bps,distance_to_strike_bps,remaining_volatility_bps,included_in_training,reason,actionable";

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct M4RecoverySources {
    pub markouts: PathBuf,
    pub microstructure_archives: Vec<PathBuf>,
    pub future_oos_events: PathBuf,
    pub frozen_models: Vec<PathBuf>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct M4RecoveryArtifactConfig {
    pub dataset_config: M2DatasetConfig,
    pub replay_tolerance: f64,
}

impl Default for M4RecoveryArtifactConfig {
    fn default() -> Self {
        Self {
            dataset_config: M2DatasetConfig::default(),
            replay_tolerance: 1e-9,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct M4RecoverySourceFile {
    pub source_id: String,
    pub original_path: PathBuf,
    pub snapshot_path: PathBuf,
    pub sha256: String,
    pub bytes: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct M4RecoverySourceManifest {
    pub schema_version: String,
    pub sources: Vec<M4RecoverySourceFile>,
    pub missing_optional_sources: Vec<PathBuf>,
    pub dataset_config: M2DatasetConfig,
    pub replay_tolerance: f64,
    pub legacy_training_summaries: BTreeMap<String, M4LegacyTrainingSummary>,
    pub actionable: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct M4LegacyTrainingSummary {
    pub model_version: String,
    pub trained_through_ms: i64,
    pub independent_events: usize,
    pub rows: usize,
    pub event_ids_available: bool,
    pub included_in_training: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct M4RecoveryArtifacts {
    pub manifest: M4RecoverySourceManifest,
    pub ledger: M4RecoveryLedger,
}

pub fn build_m4_recovery_artifacts(
    sources: &M4RecoverySources,
    output_dir: &Path,
    config: &M4RecoveryArtifactConfig,
) -> anyhow::Result<M4RecoveryArtifacts> {
    validate_config(config)?;
    ensure_output_is_empty(output_dir)?;
    ensure!(
        !sources.microstructure_archives.is_empty(),
        "M4 recovery requires at least one microstructure source"
    );
    ensure!(
        sources.frozen_models.len() == M2Candidate::ALL.len(),
        "M4 recovery requires three frozen models"
    );

    let markout_identity = hash_nonempty_file(&sources.markouts)?;
    let future_identity = hash_nonempty_file(&sources.future_oos_events)?;
    let model_identities = sources
        .frozen_models
        .iter()
        .map(|path| hash_nonempty_file(path))
        .collect::<anyhow::Result<Vec<_>>>()?;
    let mut available_microstructures = Vec::new();
    let mut missing_optional_sources = Vec::new();
    for path in &sources.microstructure_archives {
        if path.is_file() {
            available_microstructures.push((path.clone(), hash_nonempty_file(path)?));
        } else {
            missing_optional_sources.push(path.clone());
        }
    }
    ensure!(
        !available_microstructures.is_empty(),
        "M4 recovery has no available microstructure source"
    );

    fs::create_dir_all(output_dir)
        .with_context(|| format!("failed to create {}", output_dir.display()))?;
    let snapshot_root = output_dir.join(SNAPSHOT_DIR);
    fs::create_dir_all(&snapshot_root)
        .with_context(|| format!("failed to create {}", snapshot_root.display()))?;

    let mut manifest_sources = Vec::new();
    let markout_snapshot = snapshot_root.join("markouts.csv");
    snapshot_one(
        "markouts",
        &sources.markouts,
        &markout_snapshot,
        &markout_identity,
        &mut manifest_sources,
    )?;
    let future_snapshot = snapshot_root.join("future_oos_events.csv");
    snapshot_one(
        "future_oos_events",
        &sources.future_oos_events,
        &future_snapshot,
        &future_identity,
        &mut manifest_sources,
    )?;

    let mut model_snapshots = Vec::new();
    for (index, (path, identity)) in sources
        .frozen_models
        .iter()
        .zip(&model_identities)
        .enumerate()
    {
        let snapshot = snapshot_root.join(format!("model_{index:03}.json"));
        snapshot_one(
            &format!("model_{index:03}"),
            path,
            &snapshot,
            identity,
            &mut manifest_sources,
        )?;
        model_snapshots.push(snapshot);
    }

    let mut microstructure_snapshots = Vec::new();
    for (index, (path, identity)) in available_microstructures.iter().enumerate() {
        let snapshot = snapshot_root.join(format!("microstructure_{index:03}.csv"));
        snapshot_one(
            &format!("microstructure_{index:03}"),
            path,
            &snapshot,
            identity,
            &mut manifest_sources,
        )?;
        microstructure_snapshots.push((format!("microstructure_{index:03}"), snapshot));
    }

    let mut recovery_inputs = Vec::new();
    for (source_id, microstructure) in &microstructure_snapshots {
        let dataset = build_m2_dataset(&markout_snapshot, microstructure, &config.dataset_config)?;
        recovery_inputs.extend(dataset.rows.into_iter().map(|row| M4RecoveryInputRow {
            event_cluster_id: row.event_cluster_id,
            phase: row.phase,
            observation_time_ms: row.observation_time_ms,
            target_settlement_ms: row.target_settlement_ms,
            actual_up: row.actual_up,
            quality: M4RecoveryQuality::Exact,
            method: M4RecoveryMethod::RawCausalSnapshot,
            source_id: source_id.clone(),
            model_version: None,
            features: M4RecoveredFeatures {
                z_remaining: Some(row.z_remaining),
                price_change_60s_bps: row.price_change_60s_bps,
                distance_to_strike_bps: Some(row.distance_to_strike_bps),
                remaining_volatility_bps: Some(row.m0_remaining_volatility_bps),
            },
            reason: None,
        }));
    }

    let models = load_models(&model_snapshots)?;
    let legacy_training_summaries = models
        .values()
        .map(|model| {
            (
                model.candidate.name().to_string(),
                M4LegacyTrainingSummary {
                    model_version: model.model_version.clone(),
                    trained_through_ms: model.trained_through_ms,
                    independent_events: model.training_summary.independent_events,
                    rows: model.training_summary.rows,
                    event_ids_available: false,
                    included_in_training: false,
                },
            )
        })
        .collect();
    let future = load_future_events(&future_snapshot)?;
    recovery_inputs.extend(recover_future_events(
        &future,
        &models,
        config.replay_tolerance,
    ));
    let ledger = build_recovery_ledger(&recovery_inputs)?;
    let manifest = M4RecoverySourceManifest {
        schema_version: M4_RECOVERY_MANIFEST_SCHEMA.to_string(),
        sources: manifest_sources,
        missing_optional_sources,
        dataset_config: config.dataset_config.clone(),
        replay_tolerance: config.replay_tolerance,
        legacy_training_summaries,
        actionable: false,
    };
    verify_m4_recovery_source_snapshot(output_dir, &manifest)?;
    persist_ledger(&output_dir.join(M4_RECOVERY_LEDGER_FILE), &ledger)?;
    crate::storage::atomic_json::write_pretty_durable(
        &output_dir.join(M4_RECOVERY_LEDGER_JSON_FILE),
        &ledger,
    )?;
    crate::storage::atomic_json::write_pretty_durable(
        &output_dir.join(M4_RECOVERY_AUDIT_FILE),
        &ledger.audit,
    )?;
    crate::storage::atomic_json::write_pretty_durable(
        &output_dir.join(M4_RECOVERY_MANIFEST_FILE),
        &manifest,
    )?;
    Ok(M4RecoveryArtifacts { manifest, ledger })
}

pub fn load_m4_recovery_artifacts(output_dir: &Path) -> anyhow::Result<M4RecoveryArtifacts> {
    let manifest_path = output_dir.join(M4_RECOVERY_MANIFEST_FILE);
    let ledger_path = output_dir.join(M4_RECOVERY_LEDGER_JSON_FILE);
    let manifest: M4RecoverySourceManifest = serde_json::from_slice(
        &fs::read(&manifest_path)
            .with_context(|| format!("failed to read {}", manifest_path.display()))?,
    )
    .with_context(|| format!("invalid M4 recovery manifest {}", manifest_path.display()))?;
    let ledger: M4RecoveryLedger = serde_json::from_slice(
        &fs::read(&ledger_path)
            .with_context(|| format!("failed to read {}", ledger_path.display()))?,
    )
    .with_context(|| format!("invalid M4 recovery ledger {}", ledger_path.display()))?;
    ensure!(
        manifest.schema_version == M4_RECOVERY_MANIFEST_SCHEMA && !manifest.actionable,
        "unsupported or actionable M4 recovery manifest"
    );
    for source in &manifest.sources {
        let snapshot = hash_nonempty_file(&output_dir.join(&source.snapshot_path))?;
        ensure!(
            snapshot.sha256 == source.sha256 && snapshot.bytes == source.bytes,
            "M4 recovery snapshot identity changed for {}",
            source.snapshot_path.display()
        );
    }
    super::validate_recovery_ledger(&ledger)?;
    let audit_path = output_dir.join(M4_RECOVERY_AUDIT_FILE);
    let audit: super::M4RecoveryAudit = serde_json::from_slice(
        &fs::read(&audit_path)
            .with_context(|| format!("failed to read {}", audit_path.display()))?,
    )?;
    ensure!(
        audit == ledger.audit,
        "M4 recovery audit and ledger do not match"
    );
    Ok(M4RecoveryArtifacts { manifest, ledger })
}

pub fn verify_m4_recovery_source_snapshot(
    output_dir: &Path,
    manifest: &M4RecoverySourceManifest,
) -> anyhow::Result<()> {
    ensure!(
        manifest.schema_version == M4_RECOVERY_MANIFEST_SCHEMA && !manifest.actionable,
        "unsupported or actionable M4 recovery manifest"
    );
    for source in &manifest.sources {
        let original = hash_nonempty_file(&source.original_path)?;
        let snapshot = hash_nonempty_file(&output_dir.join(&source.snapshot_path))?;
        ensure!(
            original == snapshot
                && snapshot.sha256 == source.sha256
                && snapshot.bytes == source.bytes,
            "M4 recovery source identity changed for {}",
            source.original_path.display()
        );
    }
    Ok(())
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct FileIdentity {
    sha256: String,
    bytes: u64,
}

fn validate_config(config: &M4RecoveryArtifactConfig) -> anyhow::Result<()> {
    ensure!(
        config.replay_tolerance.is_finite() && config.replay_tolerance >= 0.0,
        "M4 recovery replay tolerance is invalid"
    );
    ensure!(
        config.dataset_config == M2DatasetConfig::default(),
        "M4 recovery requires frozen M2 dataset tolerances"
    );
    Ok(())
}

fn ensure_output_is_empty(output_dir: &Path) -> anyhow::Result<()> {
    if output_dir.exists() {
        ensure!(
            output_dir.is_dir() && fs::read_dir(output_dir)?.next().is_none(),
            "refusing to write M4 recovery artifacts into non-empty output directory {}",
            output_dir.display()
        );
    }
    Ok(())
}

fn hash_nonempty_file(path: &Path) -> anyhow::Result<FileIdentity> {
    let bytes = fs::read(path).with_context(|| format!("failed to read {}", path.display()))?;
    ensure!(
        !bytes.is_empty(),
        "M4 recovery source is empty: {}",
        path.display()
    );
    Ok(FileIdentity {
        sha256: format!("sha256:{:x}", Sha256::digest(&bytes)),
        bytes: bytes.len() as u64,
    })
}

fn snapshot_one(
    source_id: &str,
    original: &Path,
    snapshot: &Path,
    expected: &FileIdentity,
    manifest: &mut Vec<M4RecoverySourceFile>,
) -> anyhow::Result<()> {
    let source = File::open(original)
        .with_context(|| format!("failed to open M4 recovery source {}", original.display()))?;
    let mut prefix = source.take(expected.bytes);
    let file = File::create(snapshot)
        .with_context(|| format!("failed to create M4 snapshot {}", snapshot.display()))?;
    let mut writer = BufWriter::new(file);
    let copied_bytes = std::io::copy(&mut prefix, &mut writer).with_context(|| {
        format!(
            "failed to snapshot M4 recovery source {} to {}",
            original.display(),
            snapshot.display()
        )
    })?;
    ensure!(
        copied_bytes == expected.bytes,
        "M4 recovery source was truncated while snapshotting: {}",
        original.display()
    );
    writer.flush()?;
    writer.get_ref().sync_all()?;
    let copied = hash_nonempty_file(snapshot)?;
    ensure!(
        *expected == copied,
        "M4 recovery source prefix changed while snapshotting: {}",
        original.display()
    );
    manifest.push(M4RecoverySourceFile {
        source_id: source_id.to_string(),
        original_path: original.to_path_buf(),
        snapshot_path: snapshot
            .strip_prefix(snapshot.parent().and_then(Path::parent).unwrap())
            .unwrap()
            .to_path_buf(),
        sha256: copied.sha256,
        bytes: copied.bytes,
    });
    Ok(())
}

#[cfg(test)]
mod snapshot_tests {
    use super::*;

    #[test]
    fn snapshots_the_frozen_prefix_when_a_live_source_has_appended_rows() {
        let root = std::env::temp_dir().join(format!(
            "m4-live-prefix-{}-{}",
            std::process::id(),
            chrono::Utc::now().timestamp_nanos_opt().unwrap_or_default()
        ));
        fs::create_dir_all(&root).unwrap();
        let original = root.join("live.csv");
        let snapshot = root.join("snapshot.csv");
        fs::write(&original, "header\nrow-1\n").unwrap();
        let expected = hash_nonempty_file(&original).unwrap();
        fs::OpenOptions::new()
            .append(true)
            .open(&original)
            .unwrap()
            .write_all(b"row-2\n")
            .unwrap();
        let mut manifest = Vec::new();

        snapshot_one("live", &original, &snapshot, &expected, &mut manifest).unwrap();

        assert_eq!(fs::read_to_string(snapshot).unwrap(), "header\nrow-1\n");
        assert_eq!(manifest[0].bytes, expected.bytes);
        fs::remove_dir_all(root).unwrap();
    }
}

fn load_models(
    paths: &[PathBuf],
) -> anyhow::Result<BTreeMap<M2Candidate, FrozenM2ProbabilityModel>> {
    let mut models = BTreeMap::new();
    for path in paths {
        let model = load_m2_model(path)?;
        ensure!(
            models.insert(model.candidate, model).is_none(),
            "duplicate M4 recovery frozen model"
        );
    }
    ensure!(
        models.keys().copied().collect::<BTreeSet<_>>() == M2Candidate::ALL.into_iter().collect(),
        "incomplete M4 recovery frozen model set"
    );
    Ok(models)
}

#[derive(Debug, Clone)]
struct FutureEvent {
    candidate: M2Candidate,
    model_version: String,
    event_cluster_id: String,
    observation_time_ms: i64,
    target_settlement_ms: i64,
    up_probability: f64,
    actual_up: bool,
}

fn load_future_events(path: &Path) -> anyhow::Result<Vec<FutureEvent>> {
    let file = File::open(path)?;
    let mut lines = BufReader::new(file).lines();
    let header = lines
        .next()
        .transpose()?
        .context("M2 Future OOS CSV is empty")?;
    let names = parse_line(&header);
    let indexes = names
        .iter()
        .enumerate()
        .map(|(index, name)| (name.as_str(), index))
        .collect::<BTreeMap<_, _>>();
    for required in [
        "candidate",
        "model_version",
        "event_cluster_id",
        "observation_time_ms",
        "target_settlement_ms",
        "up_probability",
        "actual_up",
        "actionable",
    ] {
        ensure!(
            indexes.contains_key(required),
            "M2 Future OOS CSV missing `{required}`"
        );
    }
    let field = |values: &[String], name: &str| -> anyhow::Result<String> {
        values
            .get(indexes[name])
            .cloned()
            .with_context(|| format!("M2 Future OOS row missing `{name}`"))
    };
    let mut events = Vec::new();
    for line in lines {
        let values = parse_line(&line?);
        if values.iter().all(|value| value.trim().is_empty()) {
            continue;
        }
        ensure!(
            field(&values, "actionable")? == "false",
            "actionable Future OOS row"
        );
        let candidate_name = field(&values, "candidate")?;
        let candidate = M2Candidate::ALL
            .into_iter()
            .find(|candidate| candidate.name() == candidate_name)
            .context("unknown M2 Future OOS candidate")?;
        events.push(FutureEvent {
            candidate,
            model_version: field(&values, "model_version")?,
            event_cluster_id: field(&values, "event_cluster_id")?,
            observation_time_ms: field(&values, "observation_time_ms")?.parse()?,
            target_settlement_ms: field(&values, "target_settlement_ms")?.parse()?,
            up_probability: field(&values, "up_probability")?.parse()?,
            actual_up: field(&values, "actual_up")?.parse()?,
        });
    }
    Ok(events)
}

fn recover_future_events(
    events: &[FutureEvent],
    models: &BTreeMap<M2Candidate, FrozenM2ProbabilityModel>,
    replay_tolerance: f64,
) -> Vec<M4RecoveryInputRow> {
    let mut grouped = BTreeMap::<String, Vec<&FutureEvent>>::new();
    for event in events {
        grouped
            .entry(event.event_cluster_id.clone())
            .or_default()
            .push(event);
    }
    let mut rows = Vec::new();
    for event_rows in grouped.into_values() {
        let by_candidate = event_rows
            .iter()
            .map(|event| (event.candidate, *event))
            .collect::<BTreeMap<_, _>>();
        if let Some(z_event) = by_candidate.get(&M2Candidate::M2ZOnly) {
            let z_recovery = models.get(&M2Candidate::M2ZOnly).and_then(|model| {
                recover_frozen_probability_features(
                    model,
                    &z_event.model_version,
                    z_event.up_probability,
                    None,
                    None,
                    replay_tolerance,
                )
                .ok()
            });
            if let Some(mut recovery) = z_recovery {
                if let Some(momentum_event) = by_candidate.get(&M2Candidate::M2ZMomentum) {
                    if let Some(model) = models.get(&M2Candidate::M2ZMomentum) {
                        match recover_frozen_probability_features(
                            model,
                            &momentum_event.model_version,
                            momentum_event.up_probability,
                            recovery.features.z_remaining,
                            None,
                            replay_tolerance,
                        ) {
                            Ok(momentum) => {
                                recovery.features.price_change_60s_bps =
                                    momentum.features.price_change_60s_bps;
                            }
                            Err(_) => {
                                rows.push(failed_future_row(
                                    z_event,
                                    M2Phase::M2,
                                    "frozen_probability_inversion_failed",
                                ));
                                continue;
                            }
                        }
                    }
                }
                rows.push(recovered_future_row(z_event, M2Phase::M2, recovery));
            } else {
                rows.push(failed_future_row(
                    z_event,
                    M2Phase::M2,
                    "frozen_probability_inversion_failed",
                ));
            }
        } else if let Some(momentum_event) = by_candidate.get(&M2Candidate::M2ZMomentum) {
            rows.push(failed_future_row(
                momentum_event,
                M2Phase::M2,
                "missing_m2_z_probability",
            ));
        }

        if let Some(m3_event) = by_candidate.get(&M2Candidate::M3DistanceShadow) {
            match models
                .get(&M2Candidate::M3DistanceShadow)
                .and_then(|model| {
                    recover_frozen_probability_features(
                        model,
                        &m3_event.model_version,
                        m3_event.up_probability,
                        None,
                        None,
                        replay_tolerance,
                    )
                    .ok()
                }) {
                Some(recovery) => rows.push(recovered_future_row(m3_event, M2Phase::M3, recovery)),
                None => rows.push(failed_future_row(
                    m3_event,
                    M2Phase::M3,
                    "frozen_probability_inversion_failed",
                )),
            }
        }
    }
    rows
}

fn recovered_future_row(
    event: &FutureEvent,
    phase: M2Phase,
    recovery: super::M4FrozenProbabilityRecovery,
) -> M4RecoveryInputRow {
    M4RecoveryInputRow {
        event_cluster_id: event.event_cluster_id.clone(),
        phase,
        observation_time_ms: event.observation_time_ms,
        target_settlement_ms: event.target_settlement_ms,
        actual_up: event.actual_up,
        quality: recovery.quality,
        method: M4RecoveryMethod::FrozenProbabilityInversion,
        source_id: "future_oos_events".to_string(),
        model_version: Some(event.model_version.clone()),
        features: recovery.features,
        reason: recovery.reason,
    }
}

fn failed_future_row(event: &FutureEvent, phase: M2Phase, reason: &str) -> M4RecoveryInputRow {
    M4RecoveryInputRow {
        event_cluster_id: event.event_cluster_id.clone(),
        phase,
        observation_time_ms: event.observation_time_ms,
        target_settlement_ms: event.target_settlement_ms,
        actual_up: event.actual_up,
        quality: M4RecoveryQuality::Rejected,
        method: M4RecoveryMethod::Unavailable,
        source_id: "future_oos_events".to_string(),
        model_version: Some(event.model_version.clone()),
        features: M4RecoveredFeatures::default(),
        reason: Some(reason.to_string()),
    }
}

fn persist_ledger(path: &Path, ledger: &M4RecoveryLedger) -> anyhow::Result<()> {
    let file = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)?;
    let mut writer = BufWriter::new(file);
    writeln!(writer, "{LEDGER_HEADER}")?;
    for row in &ledger.rows {
        let value = |value: Option<f64>| value.map(|value| value.to_string()).unwrap_or_default();
        writeln!(
            writer,
            "{},{:?},{},{},{},{:?},{:?},{},{},{},{},{},{},{},{},{}",
            escape_field(&row.event_cluster_id),
            row.phase,
            row.observation_time_ms,
            row.target_settlement_ms,
            row.actual_up,
            row.quality,
            row.method,
            escape_field(&serde_json::to_string(&row.source_ids)?),
            escape_field(row.model_version.as_deref().unwrap_or("")),
            value(row.features.z_remaining),
            value(row.features.price_change_60s_bps),
            value(row.features.distance_to_strike_bps),
            value(row.features.remaining_volatility_bps),
            row.included_in_training,
            escape_field(row.reason.as_deref().unwrap_or("")),
            row.actionable,
        )?;
    }
    writer.flush()?;
    writer.get_ref().sync_all()?;
    Ok(())
}
