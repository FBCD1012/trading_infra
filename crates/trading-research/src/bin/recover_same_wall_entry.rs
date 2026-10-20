use anyhow::{Context, Result, ensure};
use chrono::{TimeZone, Utc};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    env, fs,
    path::{Path, PathBuf},
};
use trading_core::market_ingress::MarketFeedKind;
use trading_infra::{
    market_tape::visit_archived_market_frames,
    observability::{
        HealthState, ModuleDescriptor, ModuleKind, ObservabilityLayer, init_process_observability,
    },
    storage::{
        atomic_file::{self, Durability, WritePolicy},
        atomic_json,
    },
};
use trading_research::{
    entry_wall_recovery::{EntryWallRecovery, RecoveryCandidate},
    wall_process_collection::reproject_process_v2,
};

fn arg(name: &str, default: &str) -> PathBuf {
    let args = env::args().collect::<Vec<_>>();
    args.windows(2)
        .find(|pair| pair[0] == name)
        .map_or_else(|| PathBuf::from(default), |pair| PathBuf::from(&pair[1]))
}

fn record(path: &Path) -> Result<Value> {
    let row: Value = atomic_json::read(path)?;
    check_seal(&row)?;
    Ok(row)
}

fn seal(row: &mut Value) -> Result<()> {
    row.as_object_mut()
        .context("ENTRY_WALL_RECORD")?
        .remove("record_sha256");
    row["record_sha256"] = json!(format!("{:x}", Sha256::digest(serde_json::to_vec(row)?)));
    Ok(())
}

fn check_seal(row: &Value) -> Result<()> {
    let mut copy = row.clone();
    seal(&mut copy)?;
    ensure!(copy == *row, "ENTRY_WALL_RECORD_CHECKSUM");
    Ok(())
}

fn reason_key(reason: Option<&str>) -> String {
    reason.unwrap_or("ORIGINAL_ELIGIBLE").to_string()
}

fn count(map: &mut BTreeMap<String, usize>, key: impl Into<String>) {
    *map.entry(key.into()).or_default() += 1;
}

fn comparator(continuous_root: &Path, start: i64) -> Option<f64> {
    let path = continuous_root
        .join("windows")
        .join(start.to_string())
        .join("context.json");
    let row = record(&path).ok()?;
    row["prediction"]["interactive_probability"]
        .as_f64()
        .filter(|value| value.is_finite() && (0.0..=1.0).contains(value))
}

fn iso(ms: i64) -> String {
    Utc.timestamp_millis_opt(ms)
        .single()
        .map_or_else(|| ms.to_string(), |time| time.to_rfc3339())
}

fn published_segments(root: &Path) -> Result<Vec<PathBuf>> {
    let mut paths = fs::read_dir(root)?
        .map(|entry| entry.map(|entry| entry.path()))
        .collect::<std::io::Result<Vec<_>>>()?;
    paths.retain(|path| {
        path.file_name()
            .and_then(|name| name.to_str())
            .is_some_and(|name| {
                name.starts_with("segment-") && name.ends_with(".market-tape-v1.gz")
            })
    });
    paths.sort();
    Ok(paths)
}

fn write(path: &Path, bytes: &[u8]) -> Result<()> {
    atomic_file::write_bytes(
        path,
        bytes,
        WritePolicy::RejectExisting,
        Durability::FileAndParentSync,
    )?;
    Ok(())
}

fn main() -> Result<()> {
    let observability = init_process_observability("recover-same-wall-entry")?;
    let module = observability.module(ModuleDescriptor::new(
        "recover-same-wall-entry",
        ObservabilityLayer::Research,
        "same_wall_entry_recovery_audit.v1",
        ModuleKind::ResearchTask,
    ));
    module.started();
    let result = run();
    match &result {
        Ok(()) => module.health(
            HealthState::Healthy,
            "Read-only same-wall entry recovery audit complete; no model promoted",
        ),
        Err(error) => module.health(HealthState::Unavailable, format!("{error:#}")),
    }
    module.stopped();
    result
}

fn run() -> Result<()> {
    let process_root = arg(
        "--process-root",
        "logs/continuous_depth_collection_v3/continuous_depth/process_v1",
    );
    let continuous_root = arg(
        "--continuous-root",
        "logs/continuous_depth_collection_v3/continuous_depth",
    );
    let tape_root = arg(
        "--tape-root",
        "artifacts/market_tape_v1/agg_trade/BTCUSDT/closed",
    );
    let output = arg(
        "--output-dir",
        "artifacts/research/same_wall_entry_recovery_20261017_v1",
    );
    ensure!(
        !output.exists(),
        "ENTRY_WALL_OUTPUT_EXISTS:{}",
        output.display()
    );

    let mut evidence_paths = fs::read_dir(process_root.join("windows"))?
        .map(|entry| entry.map(|entry| entry.path().join("evidence.json")))
        .collect::<std::io::Result<Vec<_>>>()?;
    evidence_paths.retain(|path| path.is_file());
    evidence_paths.sort();

    let mut original_reasons = BTreeMap::new();
    let mut projection_failures = BTreeMap::new();
    let mut audit = vec![];
    let mut candidates = vec![];
    let mut recovered_former_rejections = 0usize;
    let mut legacy_limit_recovered = 0usize;
    let mut transient_barrier_recovered = 0usize;

    for path in &evidence_paths {
        let row = record(path)?;
        let start = row["window_start_ms"]
            .as_i64()
            .context("ENTRY_WALL_EVIDENCE_START")?;
        let original = row["rejection"].as_str().map(str::to_owned);
        count(&mut original_reasons, reason_key(original.as_deref()));
        let allowed = row["features"].is_object()
            || original.as_deref().is_some_and(|reason| {
                reason == "PROCESS_EVIDENCE_LIMIT"
                    || reason == "PROCESS_INPUT_REJECTED:PROCESS_SOURCE_NOT_READY"
            });
        if !allowed {
            audit.push(json!({"window_start_ms":start,"window_start":iso(start),
                "original_rejection":original,"projection_v2":false,"reason":"NOT_RECOVERABLE_BY_POLICY"}));
            continue;
        }
        match reproject_process_v2(path) {
            Ok(process) => {
                let hash = row["record_sha256"]
                    .as_str()
                    .context("ENTRY_WALL_EVIDENCE_HASH")?
                    .to_string();
                let was_rejected = original.is_some();
                recovered_former_rejections += usize::from(was_rejected);
                legacy_limit_recovered +=
                    usize::from(original.as_deref() == Some("PROCESS_EVIDENCE_LIMIT"));
                transient_barrier_recovered += usize::from(process.barrier_count > 0);
                audit.push(json!({"window_start_ms":start,"window_start":iso(start),
                    "original_rejection":original,"projection_v2":true,
                    "barrier_count":process.barrier_count,"barrier_duration_ms":process.barrier_duration_ms,
                    "barrier_reasons":process.barrier_reasons}));
                candidates.push(RecoveryCandidate {
                    window_start_ms: start,
                    process_evidence_sha256: hash,
                    process,
                    fixed_window_probability_comparator: comparator(&continuous_root, start),
                    original_rejection: original,
                });
            }
            Err(error) => {
                count(&mut projection_failures, error.to_string());
                audit.push(json!({"window_start_ms":start,"window_start":iso(start),
                    "original_rejection":original,"projection_v2":false,"reason":error.to_string()}));
            }
        }
    }

    let projection_candidates = candidates.len();
    let comparator_count = candidates
        .iter()
        .filter(|candidate| candidate.fixed_window_probability_comparator.is_some())
        .count();
    let mut replay = EntryWallRecovery::new(candidates)?;
    let segments = published_segments(&tape_root)?;
    let mut segments_read = 0usize;
    let mut frames_read = 0u64;
    for path in &segments {
        frames_read +=
            visit_archived_market_frames(path, MarketFeedKind::AggTrade, "BTCUSDT", |frame| {
                replay.accept_frame(frame)
            })?;
        segments_read += 1;
        if replay.is_complete() {
            break;
        }
    }
    let result = replay.finish();
    let mut pair_rejections = BTreeMap::new();
    for reason in result.rejections.values() {
        count(&mut pair_rejections, reason.clone());
    }
    for row in &mut audit {
        let Some(start) = row["window_start_ms"].as_i64() else {
            continue;
        };
        if result
            .pairs
            .iter()
            .any(|pair| pair.window_start_ms == start)
        {
            row["entry_pair"] = json!("ELIGIBLE");
        } else if let Some(reason) = result.rejections.get(&start) {
            row["entry_pair"] = json!("REJECTED");
            row["entry_pair_rejection"] = json!(reason);
        }
    }

    let pair_bytes = serde_json::to_vec_pretty(&result.pairs)?;
    let audit_bytes = serde_json::to_vec_pretty(&audit)?;
    let pair_sha = format!("{:x}", Sha256::digest(&pair_bytes));
    let audit_sha = format!("{:x}", Sha256::digest(&audit_bytes));
    let min_window = audit
        .iter()
        .filter_map(|row| row["window_start_ms"].as_i64())
        .min();
    let max_window = audit
        .iter()
        .filter_map(|row| row["window_start_ms"].as_i64())
        .max();
    let mut report = json!({
        "schema_version":"same_wall_entry_recovery_audit.v1",
        "actionable":false,
        "future_oos":false,
        "target":"first committed perpetual aggTrade at actual entry event + 600000ms",
        "fixed_window_probability_role":"descriptive comparator for a different target; not a calibrated fallback",
        "sources":{
            "process_root":process_root,
            "continuous_root":continuous_root,
            "tape_root":tape_root,
            "market":"Binance USD-M BTCUSDT perpetual",
            "raw_tape":"closed checksum-verified segments only"
        },
        "coverage":{
            "first_window_ms":min_window,
            "first_window":min_window.map(iso),
            "last_window_ms":max_window,
            "last_window":max_window.map(iso),
            "evidence_files":evidence_paths.len(),
            "projection_v2_candidates":projection_candidates,
            "fixed_window_comparators":comparator_count,
            "segments_available":segments.len(),
            "segments_read":segments_read,
            "frames_read":frames_read
        },
        "recovery":{
            "former_rejections_recovered":recovered_former_rejections,
            "legacy_point_limit_recovered":legacy_limit_recovered,
            "windows_with_transient_barriers_recovered":transient_barrier_recovered,
            "original_reasons":original_reasons,
            "projection_failures":projection_failures
        },
        "entry_pairs":{
            "eligible":result.pairs.len(),
            "rejected":result.rejections.len(),
            "rejection_reasons":pair_rejections,
            "duplicate_trades":result.duplicate_trades,
            "gap_count":result.gap_count,
            "gap_reasons":result.gap_reasons
        },
        "files":{
            "pairs":"pairs.json",
            "pairs_sha256":pair_sha,
            "audit":"windows.json",
            "audit_sha256":audit_sha
        },
        "limitations":[
            "This is a read-only historical recovery audit, not Future OOS.",
            "No model was trained or promoted.",
            "Windows outside the explicit recovery policy remain rejected.",
            "Any aggregate-trade gap or connection-generation transition inside the holding interval fails closed."
        ]
    });
    seal(&mut report)?;
    let report_bytes = serde_json::to_vec_pretty(&report)?;

    let temporary = output.with_extension(format!("tmp-{}", std::process::id()));
    ensure!(!temporary.exists(), "ENTRY_WALL_TEMP_EXISTS");
    fs::create_dir_all(&temporary)?;
    write(&temporary.join("pairs.json"), &pair_bytes)?;
    write(&temporary.join("windows.json"), &audit_bytes)?;
    write(&temporary.join("report.json"), &report_bytes)?;
    fs::rename(&temporary, &output)?;
    Ok(())
}
