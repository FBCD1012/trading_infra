use anyhow::{Context, Result, bail, ensure};
use clap::Parser;
use serde::Serialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    fs,
    io::Write,
    path::{Path, PathBuf},
};
use trading_core::microstructure_evidence::{
    ComponentAvailabilityV1, EvidenceClockV1, MicrostructureEvidenceV1,
};
use trading_research::{
    adaptive_near_depth::continuous_feature_names,
    descriptive_market_state::{DescriptiveMarketStateV1, PROTOCOL as STATE_PROTOCOL, derive},
    microstructure_evidence::{EvidenceAssemblyInputV1, SourceEvidenceInputV1, assemble},
    rolling_entry::dataset::{RollingEntryRowV1, candle_feature_names, timeline_feature_names},
    wall_process_collection::{ProcessFeatures, load_process_v2_evidence, visit_process_frames},
};

const REPORT_PROTOCOL: &str = "microstructure_evidence_replay_report.v1";
const MANIFEST_PROTOCOL: &str = "microstructure_evidence_replay_manifest.v1";
const REJECTION_PROTOCOL: &str = "microstructure_evidence_rejection.v1";

#[derive(Parser)]
#[command(about = "Deterministic target-neutral microstructure evidence replay; no trading")]
struct Args {
    #[arg(long)]
    rolling_rows: PathBuf,
    #[arg(long)]
    continuous_depth: PathBuf,
    #[arg(long)]
    wall_process: PathBuf,
    #[arg(long)]
    output_dir: PathBuf,
}

#[derive(Clone, Debug, Serialize)]
struct RejectionRow {
    schema_version: &'static str,
    window_start_ms: i64,
    as_of_ms: i64,
    reason: String,
}

#[derive(Clone, Debug)]
struct DepthAvailable {
    values: Vec<f64>,
    source: SourceEvidenceInputV1,
}

#[derive(Clone, Debug)]
enum DepthEvidence {
    Available(DepthAvailable),
    Unavailable {
        reason: String,
        source: SourceEvidenceInputV1,
    },
}

#[derive(Clone, Debug)]
struct WallAvailable {
    process: ProcessFeatures,
    source: SourceEvidenceInputV1,
}

#[derive(Clone, Debug)]
enum WallEvidence {
    Available(WallAvailable),
    Unavailable {
        reason: String,
        source: SourceEvidenceInputV1,
    },
}

#[derive(Default)]
struct SourceTracker {
    hashes: BTreeMap<PathBuf, String>,
}

impl SourceTracker {
    fn record_file(&mut self, path: &Path) -> Result<String> {
        let path = fs::canonicalize(path)
            .with_context(|| format!("EVIDENCE_SOURCE_PATH:{}", path.display()))?;
        let hash = hash_file(&path)?;
        self.record(path, hash.clone())?;
        Ok(hash)
    }

    fn record_tree(&mut self, path: &Path) -> Result<String> {
        let path = fs::canonicalize(path)
            .with_context(|| format!("EVIDENCE_SOURCE_PATH:{}", path.display()))?;
        let hash = hash_tree(&path)?;
        self.record(path, hash.clone())?;
        Ok(hash)
    }

    fn record(&mut self, path: PathBuf, hash: String) -> Result<()> {
        if let Some(previous) = self.hashes.insert(path, hash.clone()) {
            ensure!(previous == hash, "EVIDENCE_SOURCE_CHANGED_DURING_REPLAY");
        }
        Ok(())
    }

    fn verify_unchanged(&self) -> Result<()> {
        for (path, expected) in &self.hashes {
            let actual = if path.is_dir() {
                hash_tree(path)?
            } else {
                hash_file(path)?
            };
            ensure!(
                &actual == expected,
                "EVIDENCE_SOURCE_CHANGED_DURING_REPLAY:{}",
                path.display()
            );
        }
        Ok(())
    }

    fn manifest(&self) -> BTreeMap<String, String> {
        self.hashes
            .iter()
            .map(|(path, hash)| (path.to_string_lossy().into_owned(), hash.clone()))
            .collect()
    }
}

fn hash_bytes(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

fn hash_file(path: &Path) -> Result<String> {
    Ok(hash_bytes(
        &fs::read(path).with_context(|| format!("read {}", path.display()))?,
    ))
}

fn collect_files(root: &Path, directory: &Path, files: &mut Vec<PathBuf>) -> Result<()> {
    let mut entries = fs::read_dir(directory)
        .with_context(|| format!("read_dir {}", directory.display()))?
        .collect::<std::result::Result<Vec<_>, _>>()?;
    entries.sort_by_key(|entry| entry.file_name());
    for entry in entries {
        let path = entry.path();
        let kind = entry.file_type()?;
        if kind.is_dir() {
            collect_files(root, &path, files)?;
        } else if kind.is_file() {
            files.push(path.strip_prefix(root)?.to_owned());
        } else {
            bail!("EVIDENCE_SOURCE_UNSUPPORTED_ENTRY:{}", path.display());
        }
    }
    Ok(())
}

fn hash_tree(root: &Path) -> Result<String> {
    ensure!(root.is_dir(), "EVIDENCE_SOURCE_TREE");
    let mut files = Vec::new();
    collect_files(root, root, &mut files)?;
    files.sort();
    let mut hash = Sha256::new();
    for relative in files {
        let bytes = fs::read(root.join(&relative))?;
        let name = relative.to_string_lossy();
        hash.update((name.len() as u64).to_le_bytes());
        hash.update(name.as_bytes());
        hash.update((bytes.len() as u64).to_le_bytes());
        hash.update(bytes);
    }
    Ok(format!("{:x}", hash.finalize()))
}

fn read_json(path: &Path, tracker: &mut SourceTracker) -> Result<Value> {
    tracker.record_file(path)?;
    serde_json::from_slice(&fs::read(path)?).with_context(|| format!("parse {}", path.display()))
}

fn check_seal(row: &Value) -> Result<()> {
    let expected = row["record_sha256"]
        .as_str()
        .context("EVIDENCE_RECORD_SHA256")?;
    let mut copy = row.clone();
    copy.as_object_mut()
        .context("EVIDENCE_RECORD_OBJECT")?
        .remove("record_sha256");
    ensure!(
        hash_bytes(&serde_json::to_vec(&copy)?) == expected,
        "EVIDENCE_RECORD_CHECKSUM"
    );
    Ok(())
}

fn unavailable_source(kind: &str, as_of_ms: i64) -> SourceEvidenceInputV1 {
    SourceEvidenceInputV1 {
        source_identity: format!("missing:{kind}"),
        lineage_identity: format!("missing:{kind}"),
        quality_epoch: 0,
        clock: EvidenceClockV1 {
            exchange_event_at_ms: None,
            received_at_ms: as_of_ms,
            durable_at_ms: as_of_ms,
            available_at_ms: as_of_ms,
        },
    }
}

fn load_depth(
    root: &Path,
    window_start_ms: i64,
    as_of_ms: i64,
    tracker: &mut SourceTracker,
) -> Result<DepthEvidence> {
    let window = root.join("windows").join(window_start_ms.to_string());
    let depth_path = window.join("depth.json");
    let phase_path = window.join("phase_180000.json");
    if !depth_path.exists() && !phase_path.exists() {
        return Ok(DepthEvidence::Unavailable {
            reason: "DEPTH_EVIDENCE_MISSING".into(),
            source: unavailable_source("continuous-depth", as_of_ms),
        });
    }
    ensure!(
        depth_path.exists() && phase_path.exists(),
        "DEPTH_PHASE_EVIDENCE_MISSING"
    );
    let depth = read_json(&depth_path, tracker)?;
    let phase = read_json(&phase_path, tracker)?;
    check_seal(&depth)?;
    check_seal(&phase)?;
    ensure!(
        depth["window_start_ms"] == window_start_ms
            && phase["window_start_ms"] == window_start_ms
            && phase["cutoff_ms"] == window_start_ms + 180_000,
        "DEPTH_WINDOW_IDENTITY"
    );
    if !depth["features"].is_array() {
        let reason = depth["rejection"]
            .as_str()
            .unwrap_or("DEPTH_FEATURES_UNAVAILABLE")
            .to_owned();
        return Ok(DepthEvidence::Unavailable {
            reason,
            source: unavailable_source("continuous-depth-rejected", as_of_ms),
        });
    }
    let observation = &phase["observation"];
    let source_run_id = observation["receipt"]["source_run_id"]
        .as_str()
        .context("DEPTH_SOURCE_RUN_ID")?;
    ensure!(
        depth["source_run_id"].as_str() == Some(source_run_id),
        "DEPTH_SOURCE_IDENTITY_CHANGED"
    );
    let received_at_ms = observation["depth"]["received_at_ms"]
        .as_i64()
        .context("DEPTH_RECEIVED_CLOCK")?;
    let exchange_event_at_ms = observation["depth"]["exchange_event_at_ms"]
        .as_i64()
        .context("DEPTH_EXCHANGE_CLOCK")?;
    let quality_epoch = observation["depth"]["local_clock"]["quality_epoch"]
        .as_u64()
        .context("DEPTH_QUALITY_EPOCH")?;
    let values = depth["features"]
        .as_array()
        .unwrap()
        .iter()
        .map(|value| value.as_f64().context("DEPTH_FEATURE_VALUE"))
        .collect::<Result<Vec<_>>>()?;
    Ok(DepthEvidence::Available(DepthAvailable {
        values,
        source: SourceEvidenceInputV1 {
            source_identity: format!(
                "sealed-depth:{}",
                depth["record_sha256"].as_str().unwrap_or("missing")
            ),
            lineage_identity: source_run_id.into(),
            quality_epoch,
            clock: EvidenceClockV1 {
                exchange_event_at_ms: Some(exchange_event_at_ms),
                received_at_ms,
                durable_at_ms: as_of_ms,
                available_at_ms: as_of_ms,
            },
        },
    }))
}

fn load_wall(
    root: &Path,
    window_start_ms: i64,
    as_of_ms: i64,
    depth: &DepthEvidence,
    tracker: &mut SourceTracker,
) -> Result<WallEvidence> {
    let window = root.join("windows").join(window_start_ms.to_string());
    let evidence_path = window.join("evidence.json");
    if !evidence_path.exists() {
        return Ok(WallEvidence::Unavailable {
            reason: "WALL_EVIDENCE_MISSING".into(),
            source: unavailable_source("wall-process", as_of_ms),
        });
    }
    if !matches!(depth, DepthEvidence::Available(_)) {
        return Ok(WallEvidence::Unavailable {
            reason: "WALL_REQUIRES_AVAILABLE_DEPTH".into(),
            source: unavailable_source("wall-process", as_of_ms),
        });
    }
    tracker.record_tree(&window)?;
    let (_record_hash, process) = load_process_v2_evidence(&evidence_path)?;
    let mut first_source = None::<String>;
    let mut first_epoch = None::<u64>;
    let mut last_received_at_ms = 0_i64;
    let mut last_generated_at_ms = 0_i64;
    visit_process_frames(&evidence_path, |frame| {
        let epoch = frame.quality_epoch.context("WALL_QUALITY_EPOCH")?;
        if let Some(source) = &first_source {
            ensure!(source == &frame.source_run_id, "WALL_SOURCE_CHANGED");
            ensure!(first_epoch == Some(epoch), "WALL_QUALITY_EPOCH_CHANGED");
        } else {
            first_source = Some(frame.source_run_id.clone());
            first_epoch = Some(epoch);
        }
        last_received_at_ms = frame.received_at_ms;
        last_generated_at_ms = frame.generated_at_ms;
        Ok(())
    })?;
    let source_run_id = first_source.context("WALL_SOURCE_MISSING")?;
    ensure!(
        process.source_run_id == source_run_id,
        "WALL_PROJECTION_SOURCE_CHANGED"
    );
    Ok(WallEvidence::Available(WallAvailable {
        process,
        source: SourceEvidenceInputV1 {
            source_identity: source_run_id.clone(),
            lineage_identity: source_run_id,
            quality_epoch: first_epoch.unwrap(),
            clock: EvidenceClockV1 {
                exchange_event_at_ms: Some(last_generated_at_ms),
                received_at_ms: last_received_at_ms,
                durable_at_ms: as_of_ms,
                available_at_ms: as_of_ms,
            },
        },
    }))
}

fn replay_source(
    kind: &str,
    rolling_hash: &str,
    row: &RollingEntryRowV1,
    as_of_ms: i64,
) -> SourceEvidenceInputV1 {
    SourceEvidenceInputV1 {
        source_identity: format!(
            "reconstructed-{kind}:{rolling_hash}:{}",
            row.identity.window_start_ms
        ),
        lineage_identity: row.provenance.clone(),
        quality_epoch: 0,
        clock: EvidenceClockV1 {
            exchange_event_at_ms: Some(row.identity.entry.event_time_ms),
            received_at_ms: row.identity.entry.received_at_ms,
            durable_at_ms: as_of_ms,
            available_at_ms: as_of_ms,
        },
    }
}

fn availability(value: &ComponentAvailabilityV1) -> bool {
    matches!(value, ComponentAvailabilityV1::Available)
}

fn increment_component(
    counts: &mut BTreeMap<String, BTreeMap<String, usize>>,
    name: &str,
    available: bool,
) {
    *counts
        .entry(name.into())
        .or_default()
        .entry(
            if available {
                "available"
            } else {
                "unavailable"
            }
            .into(),
        )
        .or_default() += 1;
}

fn json_lines<T: Serialize>(rows: &[T]) -> Result<Vec<u8>> {
    let mut bytes = Vec::new();
    for row in rows {
        serde_json::to_writer(&mut bytes, row)?;
        bytes.push(b'\n');
    }
    Ok(bytes)
}

fn pretty_json(value: &Value) -> Result<Vec<u8>> {
    let mut bytes = serde_json::to_vec_pretty(value)?;
    bytes.push(b'\n');
    Ok(bytes)
}

fn sync_write(path: &Path, bytes: &[u8]) -> Result<()> {
    let mut file = fs::OpenOptions::new()
        .create_new(true)
        .write(true)
        .open(path)?;
    file.write_all(bytes)?;
    file.sync_all()?;
    Ok(())
}

fn publish(
    output: &Path,
    evidence: &[MicrostructureEvidenceV1],
    states: &[DescriptiveMarketStateV1],
    rejections: &[RejectionRow],
    report: Value,
    sources: BTreeMap<String, String>,
) -> Result<()> {
    ensure!(!output.exists(), "EVIDENCE_REPLAY_OUTPUT_EXISTS");
    let parent = output
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    fs::create_dir_all(parent)?;
    let name = output
        .file_name()
        .and_then(|name| name.to_str())
        .context("EVIDENCE_REPLAY_OUTPUT_NAME")?;
    let staging = parent.join(format!(".{name}.{}.staging", std::process::id()));
    ensure!(!staging.exists(), "EVIDENCE_REPLAY_STAGING_EXISTS");
    fs::create_dir(&staging)?;
    let result = (|| -> Result<()> {
        let payloads = BTreeMap::from([
            ("evidence.jsonl".to_owned(), json_lines(evidence)?),
            ("states.jsonl".to_owned(), json_lines(states)?),
            ("rejections.jsonl".to_owned(), json_lines(rejections)?),
            ("report.json".to_owned(), pretty_json(&report)?),
        ]);
        let file_hashes = payloads
            .iter()
            .map(|(name, bytes)| (name.clone(), hash_bytes(bytes)))
            .collect::<BTreeMap<_, _>>();
        for (name, bytes) in &payloads {
            sync_write(&staging.join(name), bytes)?;
        }
        let manifest = json!({
            "schema_version": MANIFEST_PROTOCOL,
            "evidence_protocol": trading_core::microstructure_evidence::PROTOCOL,
            "state_protocol": STATE_PROTOCOL,
            "future_oos": false,
            "actionable": false,
            "probability_changed": false,
            "clock_semantics": "RECONSTRUCTED_CAUSAL_BOUND_NOT_LIVE_DURABILITY",
            "source_hashes": sources,
            "files_sha256": file_hashes
        });
        sync_write(&staging.join("manifest.json"), &pretty_json(&manifest)?)?;
        fs::File::open(&staging)?.sync_all()?;
        fs::rename(&staging, output)?;
        fs::File::open(parent)?.sync_all()?;
        Ok(())
    })();
    if result.is_err() && staging.exists() {
        let _ = fs::remove_dir_all(&staging);
    }
    result
}

fn state_name(state: &DescriptiveMarketStateV1) -> Result<String> {
    serde_json::to_value(state.label)?
        .as_str()
        .map(str::to_owned)
        .context("EVIDENCE_STATE_LABEL")
}

fn main() -> Result<()> {
    let args = Args::parse();
    ensure!(!args.output_dir.exists(), "EVIDENCE_REPLAY_OUTPUT_EXISTS");
    let mut tracker = SourceTracker::default();
    let rolling_hash = tracker.record_file(&args.rolling_rows)?;
    let mut rows: Vec<RollingEntryRowV1> = serde_json::from_slice(&fs::read(&args.rolling_rows)?)?;
    rows.sort_by_key(|row| row.identity.window_start_ms);
    ensure!(!rows.is_empty(), "EVIDENCE_REPLAY_EMPTY");
    for pair in rows.windows(2) {
        ensure!(
            pair[0].identity.window_start_ms < pair[1].identity.window_start_ms,
            "EVIDENCE_REPLAY_DUPLICATE_WINDOW"
        );
    }

    let total = rows.len();
    let mut evidence_rows = Vec::new();
    let mut states = Vec::new();
    let mut rejections = Vec::new();
    for row in rows {
        let start = row.identity.window_start_ms;
        let as_of_ms = row.identity.entry.received_at_ms;
        let outcome = (|| -> Result<(MicrostructureEvidenceV1, DescriptiveMarketStateV1)> {
            let depth = load_depth(&args.continuous_depth, start, as_of_ms, &mut tracker)?;
            let wall = load_wall(&args.wall_process, start, as_of_ms, &depth, &mut tracker)?;
            let depth_source = match &depth {
                DepthEvidence::Available(value) => value.source.clone(),
                DepthEvidence::Unavailable { source, .. } => source.clone(),
            };
            let wall_source = match &wall {
                WallEvidence::Available(value) => value.source.clone(),
                WallEvidence::Unavailable { source, .. } => source.clone(),
            };
            let depth_features = match &depth {
                DepthEvidence::Available(value) => Some(value.values.as_slice()),
                DepthEvidence::Unavailable { .. } => None,
            };
            let depth_rejection = match &depth {
                DepthEvidence::Available(_) => None,
                DepthEvidence::Unavailable { reason, .. } => Some(reason.as_str()),
            };
            let wall_process = match &wall {
                WallEvidence::Available(value) => Some(&value.process),
                WallEvidence::Unavailable { .. } => None,
            };
            let wall_rejection = match &wall {
                WallEvidence::Available(_) => None,
                WallEvidence::Unavailable { reason, .. } => Some(reason.as_str()),
            };
            let evidence = assemble(EvidenceAssemblyInputV1 {
                symbol: "BTCUSDT",
                as_of_ms,
                trade_source: replay_source("trade", &rolling_hash, &row, as_of_ms),
                timeline_feature_names: &timeline_feature_names(),
                timeline_features: &row.timeline_features,
                depth_source,
                depth_feature_names: &continuous_feature_names(),
                depth_features,
                depth_rejection,
                wall_source,
                wall_process,
                wall_rejection,
                regime_source: replay_source("regime", &rolling_hash, &row, as_of_ms),
                candle_feature_names: &candle_feature_names(),
                candle_features: Some(&row.candle_features),
                regime_rejection: None,
            })?;
            let state = derive(&evidence)?;
            Ok((evidence, state))
        })();
        match outcome {
            Ok((evidence, state)) => {
                evidence_rows.push(evidence);
                states.push(state);
            }
            Err(error) => rejections.push(RejectionRow {
                schema_version: REJECTION_PROTOCOL,
                window_start_ms: start,
                as_of_ms,
                reason: error.to_string(),
            }),
        }
    }
    tracker.verify_unchanged()?;

    let mut components = BTreeMap::<String, BTreeMap<String, usize>>::new();
    let mut radii = Vec::new();
    let mut wall_bid = 0_usize;
    let mut wall_ask = 0_usize;
    for row in &evidence_rows {
        increment_component(
            &mut components,
            "trade",
            availability(&row.trade.availability),
        );
        increment_component(
            &mut components,
            "response",
            availability(&row.response.availability),
        );
        increment_component(
            &mut components,
            "depth",
            availability(&row.depth.availability),
        );
        increment_component(
            &mut components,
            "wall",
            availability(&row.wall.availability),
        );
        increment_component(
            &mut components,
            "regime",
            availability(&row.regime.availability),
        );
        if let Some(depth) = &row.depth.facts {
            radii.push(depth.common_certified_radius_bps);
        }
        if let Some(wall) = &row.wall.facts {
            wall_bid += usize::from(wall.bid.is_some());
            wall_ask += usize::from(wall.ask.is_some());
        }
    }
    for name in ["trade", "response", "depth", "wall", "regime"] {
        let count = components.entry(name.into()).or_default();
        count.entry("available".into()).or_default();
        count.entry("unavailable".into()).or_default();
    }
    let mut prevalence = BTreeMap::<String, usize>::new();
    let mut with_contradictions = 0_usize;
    for state in &states {
        *prevalence.entry(state_name(state)?).or_default() += 1;
        with_contradictions += usize::from(!state.contradicting_fact_ids.is_empty());
    }
    let radius = if radii.is_empty() {
        json!({"count":0,"minimum":null,"maximum":null,"mean":null})
    } else {
        json!({
            "count": radii.len(),
            "minimum": radii.iter().copied().fold(f64::INFINITY, f64::min),
            "maximum": radii.iter().copied().fold(f64::NEG_INFINITY, f64::max),
            "mean": radii.iter().sum::<f64>() / radii.len() as f64
        })
    };
    let sources = tracker.manifest();
    let report = json!({
        "schema_version": REPORT_PROTOCOL,
        "future_oos": false,
        "actionable": false,
        "probability_changed": false,
        "clock_semantics": "RECONSTRUCTED_CAUSAL_BOUND_NOT_LIVE_DURABILITY",
        "cohort": {"total":total,"accepted":evidence_rows.len(),"rejected":rejections.len()},
        "component_availability": components,
        "radius_bps": radius,
        "wall_evidence_coverage": {
            "available": evidence_rows.iter().filter(|row| row.wall.facts.is_some()).count(),
            "sampled_projection_only": evidence_rows.iter().filter(|row| row.wall.facts.is_some()).count(),
            "bid_available": wall_bid,
            "ask_available": wall_ask
        },
        "state_prevalence": prevalence,
        "contradiction_prevalence": {
            "with_contradictions": with_contradictions,
            "without_contradictions": states.len() - with_contradictions
        },
        "source_hashes": sources
    });
    publish(
        &args.output_dir,
        &evidence_rows,
        &states,
        &rejections,
        report,
        sources,
    )?;
    println!(
        "PASS accepted={} rejected={} future_oos=false actionable=false probability_changed=false",
        evidence_rows.len(),
        rejections.len()
    );
    Ok(())
}
