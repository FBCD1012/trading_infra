//! Read-only archive inventory. A surviving manifest is not surviving evidence.
use anyhow::{ensure, Result};
use serde_json::{json, Value};
use std::{
    collections::BTreeSet,
    fs,
    path::{Path, PathBuf},
};
use trading_infra::liquidity_wall_storage::{
    load_and_verify_wall_partition, WallFactPartitionManifestV1,
};

fn manifests(root: &Path, out: &mut Vec<PathBuf>) -> Result<()> {
    for entry in fs::read_dir(root)? {
        let entry = entry?;
        let ty = entry.file_type()?;
        if ty.is_dir() {
            manifests(&entry.path(), out)?;
        } else if ty.is_file()
            && entry
                .file_name()
                .to_string_lossy()
                .ends_with(".manifest.json")
        {
            out.push(entry.path());
        }
    }
    Ok(())
}
pub fn audit(root: &Path, window_starts: &[i64]) -> Result<Value> {
    let mut files = vec![];
    manifests(root, &mut files)?;
    files.sort();
    let (mut missing, mut verified, mut rows, mut available, mut execution, mut refill, mut cancel) =
        (0, 0, 0, 0, 0, 0, 0);
    let mut partitions = vec![];
    let mut candidate_windows = BTreeSet::new();
    let mut identities = BTreeSet::new();
    for path in &files {
        let m: WallFactPartitionManifestV1 = serde_json::from_slice(&fs::read(path)?)?;
        ensure!(
            m.stream_name == "wall_lifecycle" && m.symbol == "BTCUSDT",
            "LIFECYCLE_ARCHIVE_IDENTITY"
        );
        // Published files are siblings; don't follow a manifest's arbitrary external path.
        let name = Path::new(&m.relative_gzip_path)
            .file_name()
            .ok_or_else(|| anyhow::anyhow!("GZIP_NAME"))?;
        let gzip = path.parent().unwrap().join(name);
        if !gzip.is_file() {
            missing += 1;
            partitions.push(
                json!({"manifest":path,"status":"MISSING_PAYLOAD","claimed_rows":m.row_count}),
            );
            continue;
        }
        let (m, records) = load_and_verify_wall_partition(&gzip, path)?;
        verified += 1;
        for record in records {
            ensure!(
                record.schema_version == "wall_lifecycle.v2"
                    && record.run_id == m.run_id
                    && record.config_hash == m.config_hash
                    && record.symbol == m.symbol,
                "LIFECYCLE_RECORD_IDENTITY"
            );
            let v: Value = serde_json::from_str(&record.payload_json)?;
            let event: trading_core::liquidity_wall_v2::WallLifecycleEventV2 =
                serde_json::from_value(v.clone())?;
            ensure!(
                event.wall_id == event.observation.wall_id
                    && event.observed_at.timestamp_millis() == record.observed_at_ms,
                "LIFECYCLE_EVENT_IDENTITY"
            );
            rows += 1;
            available += usize::from(v["available_at_ms"].as_i64().is_some());
            execution += usize::from(event.observation.matched_trade_quantity > 0.);
            refill += usize::from(event.observation.refilled_quantity > 0.);
            cancel += usize::from(event.observation.estimated_cancelled_quantity > 0.);
            identities.insert((record.run_id, event.wall_id));
            for &start in window_starts {
                if (start + 120000..=start + 180000).contains(&record.observed_at_ms) {
                    candidate_windows.insert(start);
                }
            }
        }
        partitions.push(json!({"manifest":path,"gzip":gzip,"status":"VERIFIED","rows":m.row_count,
            "first_ms":m.first_observed_at_ms,"last_ms":m.last_observed_at_ms,"gzip_sha256":m.gzip_sha256,"uncompressed_sha256":m.uncompressed_sha256}));
    }
    Ok(
        json!({"protocol":"dynamic_wall_archive_audit.v1","audited_at":chrono::Utc::now(),"root":root,
        "manifest_count":files.len(),"missing_payload_partitions":missing,"verified_partitions":verified,"verified_rows":rows,
        "unique_run_wall_ids":identities.len(),"rows_with_availability_timestamp":available,
        "rows_with_positive_cumulative_execution":execution,"rows_with_positive_cumulative_refill":refill,"rows_with_positive_cumulative_cancel":cancel,
        "base_windows":window_starts.len(),"base_windows_with_any_lifecycle_record_in_phase_interval":candidate_windows.len(),
        "training_ready":false,"reason":"Transition-only legacy archive lacks continuous availability-certified history; overlap alone is not training eligibility",
        "partitions":partitions}),
    )
}
