use super::data::{profile_observations, validate_dataset_row};
use crate::fixed_joint_oos::FrozenJoint;
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::{Path, PathBuf},
};

pub fn parse_snapshot(bytes: &[u8]) -> Result<(Vec<Value>, usize)> {
    let complete = bytes.iter().rposition(|b| *b == b'\n').map_or(0, |i| i + 1);
    let mut rows = vec![];
    for (i, line) in bytes[..complete].split(|b| *b == b'\n').enumerate() {
        if line.iter().all(u8::is_ascii_whitespace) {
            continue;
        }
        rows.push(
            serde_json::from_slice(line)
                .with_context(|| format!("invalid complete JSONL row {}", i + 1))?,
        );
    }
    Ok((rows, bytes.len() - complete))
}

fn digest(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

fn entries(root: &Path) -> Result<Vec<PathBuf>> {
    if !root.exists() {
        return Ok(vec![]);
    }
    let mut paths = fs::read_dir(root)?
        .map(|x| x.map(|x| x.path()))
        .collect::<std::io::Result<Vec<_>>>()?;
    paths.sort();
    Ok(paths)
}

fn profile_rows(rows: &[Value]) -> Value {
    let mut schemas: BTreeMap<String, usize> = BTreeMap::new();
    let mut ids = BTreeSet::new();
    let mut duplicates = 0;
    let mut windows = BTreeSet::new();
    let mut times = BTreeSet::new();
    let mut reasons: BTreeMap<String, usize> = BTreeMap::new();
    for r in rows {
        *schemas
            .entry(r["schema_version"].as_str().unwrap_or("UNSPECIFIED").into())
            .or_default() += 1;
        if let Some(id) = r["checkpoint_id"]
            .as_str()
            .or_else(|| r["event_id"].as_str())
            .or_else(|| r["episode_id"].as_str())
        {
            if !ids.insert(id) {
                duplicates += 1;
            }
        }
        if let Some(t) = r["window_start_ms"].as_i64() {
            windows.insert(t);
        }
        if let Some(t) = r["observed_at_ms"]
            .as_i64()
            .or_else(|| r["recorded_at_ms"].as_i64())
        {
            times.insert(t);
        }
        if let Some(s) = r["reason"].as_str() {
            *reasons.entry(s.into()).or_default() += 1;
        }
    }
    json!({"rows":rows.len(),"schemas":schemas,"distinct_identity_values":ids.len(),"repeated_identity_values":duplicates,
      "distinct_windows":windows.len(),"first_record_ms":times.first(),"last_record_ms":times.last(),"reasons":reasons})
}

/// Discovery ledger only: never claims that a source count equals training rows.
pub fn run(root: &Path, frozen_path: &Path, output: &Path) -> Result<()> {
    ensure!(!output.exists(), "immutable output exists");
    let started = chrono::Utc::now();
    let frozen = FrozenJoint::load(frozen_path)?;
    let cutoff = frozen.cutoff();
    let mut sources = vec![];
    let mut observations = vec![];
    let mut warnings = vec![];
    for dir in entries(&root.join("logs"))? {
        let name = dir.file_name().unwrap().to_string_lossy();
        if !name.starts_with("shock_candidate_future_oos_") || !dir.is_dir() {
            continue;
        }
        for kind in [
            "observations",
            "settlements",
            "rejections",
            "checkpoints",
            "episodes",
            "quality_decisions",
        ] {
            let path = dir.join(format!("{kind}.jsonl"));
            if !path.is_file() {
                continue;
            }
            let bytes = fs::read(&path)?;
            let sha = digest(&bytes);
            let (rows, tail) =
                parse_snapshot(&bytes).with_context(|| path.display().to_string())?;
            let mut summary = profile_rows(&rows);
            summary["path"] = json!(path.strip_prefix(root)?);
            summary["sha256"] = json!(sha);
            summary["captured_bytes"] = json!(bytes.len());
            summary["incomplete_tail_bytes"] = json!(tail);
            if kind == "observations" {
                summary["fixed_joint_snapshot_candidates"] = profile_observations(&rows, cutoff);
                observations.extend(
                    rows.into_iter()
                        .filter(|r| r["schema_version"] == "shock_candidate_future_oos.v3"),
                );
            }
            sources.push(summary);
        }
    }
    let mut datasets = vec![];
    for dir in entries(&root.join("artifacts/research"))? {
        let name = dir.file_name().unwrap().to_string_lossy();
        if !(name.starts_with("microstructure_joint_dataset")
            || name.starts_with("rolling_entry_dataset")
            || name.starts_with("rolling_history_"))
        {
            continue;
        }
        let path = dir.join("dataset.json");
        if !path.is_file() {
            continue;
        }
        let bytes = fs::read(&path)?;
        let value: Value = serde_json::from_slice(&bytes)?;
        let Some(rows) = value.as_array() else {
            warnings.push(format!("{}: non-array dataset", path.display()));
            continue;
        };
        let mut rejected: BTreeMap<String, usize> = BTreeMap::new();
        let mut admitted = BTreeSet::new();
        let mut repeats = 0;
        for row in rows {
            match validate_dataset_row(row, cutoff) {
                Ok(()) => {
                    if !admitted.insert(row["window_start_ms"].as_i64().unwrap()) {
                        repeats += 1;
                    }
                }
                Err(e) => {
                    *rejected.entry(e.to_string()).or_default() += 1;
                }
            }
        }
        let report = dir.join("report.json");
        let metadata: Value = if report.is_file() {
            serde_json::from_slice(&fs::read(report)?)?
        } else {
            Value::Null
        };
        datasets.push(json!({"path":path.strip_prefix(root)?,"sha256":digest(&bytes),"rows":rows.len(),
          "fixed_target_contract_windows":admitted.len(),"duplicate_valid_windows":repeats,"rejections":rejected,
          "source_tier":metadata["source_tier"],"reported_rejections":metadata["rejections"],
          "reported_source_windows":metadata["observed_windows"],"online_availability_verified":metadata["online_availability_verified"],
          "training_ready":false,"note":"contract checks only; feature provenance, source snapshots and label validation still required"}));
    }
    let mut archives = vec![];
    for base in [
        "artifacts/research_archives",
        "artifacts/storage_archives",
        "artifacts/schema_archives",
    ] {
        for path in entries(&root.join(base))? {
            archives.push(json!({"path":path.strip_prefix(root)?,"bytes":fs::metadata(&path)?.len(),"directory":path.is_dir(),"contents_inspected":false}));
        }
    }
    let mut tape = vec![];
    for feed in [
        "agg_trade",
        "depth",
        "book_ticker",
        "futures",
        "liquidation",
    ] {
        let paths = entries(&root.join(format!("artifacts/market_tape_v1/{feed}/BTCUSDT/closed")))?;
        tape.push(json!({"feed":feed,"closed_manifests":paths.iter().filter(|p|p.extension().is_some_and(|e|e=="json")).count(),"checksums_validated":false}));
    }
    let report = json!({"schema_version":"joint_microstructure_source_ledger.v1","started_at":started,"completed_at":chrono::Utc::now(),
      "frozen_joint_sha256":digest(&fs::read(frozen_path)?),"base_and_joint_cutoff_ms":cutoff,
      "target":"phase180 -> original T0+600, relative to T0 strike","actionable":false,"future_oos":false,
      "sources":sources,"deduplicated_v3_snapshot_candidates":profile_observations(&observations,cutoff),
      "datasets":datasets,"archive_discovery":archives,"tape_discovery":tape,"warnings":warnings,
      "status":"SOURCE_INVENTORY_NOT_TRAINING_DATASET",
      "limitations":["Files captured independently; not a simultaneous transaction snapshot","Original shock settlements are not fixed joint labels",
        "Candidate snapshot counts are not training-ready rows","Archives listed but not expanded; no claim of exhaustive archived row coverage",
        "Public-history trade archives cannot supply missing local Wall observations"]});
    fs::create_dir_all(output)?;
    trading_infra::storage::atomic_json::write_pretty(&output.join("source_ledger.json"), &report)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn partial_active_tail_is_reported_not_parsed() {
        let (rows, tail) = parse_snapshot(b"{\"a\":1}\n{\"a\":").unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(tail, 5);
    }
    #[test]
    fn corrupt_complete_record_is_not_silently_skipped() {
        assert!(parse_snapshot(b"{bad}\n").is_err());
    }
}
