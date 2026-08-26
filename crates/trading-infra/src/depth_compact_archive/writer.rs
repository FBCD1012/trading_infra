use super::*;
#[derive(Debug)]
pub struct DepthCompactArchiveWriter {
    root: PathBuf,
    symbol: String,
    retention_days: u32,
    active: Option<ActiveCompactPartition>,
}

#[derive(Debug)]
pub(super) struct ActiveCompactPartition {
    pub(super) hour_start_ms: i64,
    pub(super) staging_path: PathBuf,
    pub(super) rows: Vec<DepthCompactSecondV1>,
}

impl DepthCompactArchiveWriter {
    pub fn open(
        root: impl AsRef<Path>,
        symbol: impl Into<String>,
        retention_days: u32,
    ) -> anyhow::Result<Self> {
        ensure!(
            retention_days > 0,
            "compact depth retention must be positive"
        );
        let symbol = symbol.into();
        ensure!(!symbol.trim().is_empty(), "compact depth symbol is empty");
        Ok(Self {
            root: root.as_ref().to_path_buf(),
            symbol,
            retention_days,
            active: None,
        })
    }

    pub fn append(
        &mut self,
        row: DepthCompactSecondV1,
    ) -> anyhow::Result<Option<DepthCompactPartitionManifestV1>> {
        validate_compact_row(&row, &self.symbol)?;
        let hour_start_ms = row.bucket_start_ms.div_euclid(HOUR_MS) * HOUR_MS;
        let finalized = if self
            .active
            .as_ref()
            .is_some_and(|active| active.hour_start_ms != hour_start_ms)
        {
            let active_hour = self.active.as_ref().map(|active| active.hour_start_ms);
            ensure!(
                active_hour.is_none_or(|active_hour| hour_start_ms > active_hour),
                "compact depth row moved backwards from hour {:?} to {hour_start_ms}",
                active_hour
            );
            self.finalize_active()?
        } else {
            None
        };

        if self.active.is_none() {
            self.active = Some(self.open_active(hour_start_ms)?);
        }
        let active = self.active.as_mut().expect("active partition initialized");
        if let Some(position) = active
            .rows
            .iter()
            .position(|existing| existing.bucket_start_ms == row.bucket_start_ms)
        {
            ensure!(
                active.rows[position] == row,
                "compact depth staging conflict at bucket {}",
                row.bucket_start_ms
            );
            return Ok(finalized);
        }
        ensure!(
            active
                .rows
                .last()
                .is_none_or(|last| row.bucket_start_ms > last.bucket_start_ms),
            "compact depth rows are not chronological"
        );

        let line = compact_row_to_csv(&row)?;
        let mut file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&active.staging_path)
            .with_context(|| {
                format!(
                    "failed to append compact staging {}",
                    active.staging_path.display()
                )
            })?;
        writeln!(file, "{line}")?;
        file.flush()?;
        file.sync_all()?;
        active.rows.push(row);
        Ok(finalized)
    }

    pub fn active_staging_path(&self) -> Option<&Path> {
        self.active
            .as_ref()
            .map(|active| active.staging_path.as_path())
    }

    pub fn shutdown(&mut self) -> anyhow::Result<Option<DepthCompactPartitionManifestV1>> {
        self.shutdown_at(Utc::now().timestamp_millis())
    }

    /// Closes the writer using an explicit clock while preserving an hour that
    /// has not reached its boundary. This keeps offline publication and tests
    /// deterministic without reintroducing forced publication on shutdown.
    pub fn shutdown_at(
        &mut self,
        now_ms: i64,
    ) -> anyhow::Result<Option<DepthCompactPartitionManifestV1>> {
        if self
            .active
            .as_ref()
            .is_some_and(|active| active.hour_start_ms.saturating_add(HOUR_MS) > now_ms)
        {
            self.active.take();
            return Ok(None);
        }
        self.finalize_active()
    }

    pub fn prune_finalized(&mut self, now_ms: i64) -> anyhow::Result<u64> {
        let cutoff_ms = now_ms.saturating_sub(i64::from(self.retention_days) * DAY_MS);
        let mut manifests = Vec::new();
        collect_manifest_paths(&self.root, &mut manifests)?;
        let mut removed = 0_u64;
        for manifest_path in manifests {
            let manifest: DepthCompactPartitionManifestV1 =
                match serde_json::from_slice(&fs::read(&manifest_path)?) {
                    Ok(manifest) => manifest,
                    Err(_) => continue,
                };
            if manifest.hour_start_ms >= cutoff_ms {
                continue;
            }
            let (gzip_path, expected_manifest_path) =
                final_partition_paths(&self.root, manifest.hour_start_ms);
            if expected_manifest_path != manifest_path
                || load_and_verify_partition(&gzip_path, &manifest_path).is_err()
            {
                continue;
            }
            fs::remove_file(&gzip_path)?;
            fs::remove_file(&manifest_path)?;
            removed = removed.saturating_add(1);
        }
        Ok(removed)
    }

    fn open_active(&self, hour_start_ms: i64) -> anyhow::Result<ActiveCompactPartition> {
        let staging_path = staging_partition_path(&self.root, hour_start_ms);
        if let Some(parent) = staging_path.parent() {
            fs::create_dir_all(parent)?;
        }
        let rows = if staging_path.exists() {
            load_staging_rows(&staging_path, &self.symbol, hour_start_ms)?
        } else {
            let mut file = OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&staging_path)?;
            writeln!(file, "{}", COMPACT_CSV_FIELDS.join(","))?;
            file.flush()?;
            file.sync_all()?;
            Vec::new()
        };
        Ok(ActiveCompactPartition {
            hour_start_ms,
            staging_path,
            rows,
        })
    }

    fn finalize_active(&mut self) -> anyhow::Result<Option<DepthCompactPartitionManifestV1>> {
        let Some(active) = self.active.take() else {
            return Ok(None);
        };
        if active.rows.is_empty() {
            return Ok(None);
        }
        match publish_staging(&self.root, &self.symbol, &active) {
            Ok(manifest) => Ok(Some(manifest)),
            Err(error) if is_immutable_partition_conflict(&error) => {
                let parent = active
                    .staging_path
                    .parent()
                    .context("compact staging has no parent")?;
                let conflict_path = parent.join(format!(
                    "{}.conflict-{}-{}",
                    active
                        .staging_path
                        .file_name()
                        .and_then(|name| name.to_str())
                        .unwrap_or("compact.csv.staging"),
                    std::process::id(),
                    Utc::now().timestamp_nanos_opt().unwrap_or_default()
                ));
                if let Err(quarantine_error) = fs::rename(&active.staging_path, &conflict_path) {
                    self.active = Some(active);
                    return Err(quarantine_error).with_context(|| {
                        format!("failed to isolate compact partition after {error:#}")
                    });
                }
                sync_directory(parent)?;
                Err(error)
            }
            Err(error) => {
                self.active = Some(active);
                Err(error)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_root(name: &str) -> PathBuf {
        std::env::temp_dir().join(format!(
            "trading-system-compact-writer-{}-{}-{name}",
            std::process::id(),
            Utc::now().timestamp_nanos_opt().unwrap_or_default()
        ))
    }

    fn row(bucket_start_ms: i64) -> DepthCompactSecondV1 {
        DepthCompactSecondV1 {
            schema_version: DEPTH_COMPACT_SCHEMA_V1.to_string(),
            symbol: "BTCUSDT".to_string(),
            bucket_start_ms,
            bucket_end_ms: bucket_start_ms + SECOND_MS,
            last_exchange_event_time_ms: Some(bucket_start_ms + 900),
            last_received_time_ms: bucket_start_ms + 950,
            input_row_count: 1,
            distinct_update_count: 1,
            bid_add_qty: 1.0,
            ask_add_qty: 0.0,
            bid_cancel_qty: 0.0,
            ask_cancel_qty: 0.0,
            bid_execute_qty: 0.0,
            ask_execute_qty: 0.0,
            bid_pulling_count: 0,
            ask_pulling_count: 0,
            bid_refill_count: 1,
            ask_refill_count: 0,
            bid_add_then_cancel_qty: 0.0,
            ask_add_then_cancel_qty: 0.0,
            bid_cancel_then_refill_qty: 0.0,
            ask_cancel_then_refill_qty: 0.0,
            cancel_to_execute_ratio: None,
            cancel_asymmetry: None,
            max_churn_score: 0.0,
            max_vacuum_score: 0.0,
            rapid_execution_count: 0,
            suspected_spoof_count: 0,
            late_source_row_count: 0,
            dropped_source_row_count: 0,
            data_quality_flags: Vec::new(),
        }
    }

    fn files_with_fragment(root: &Path, fragment: &str) -> Vec<PathBuf> {
        fn visit(path: &Path, fragment: &str, output: &mut Vec<PathBuf>) {
            let Ok(entries) = fs::read_dir(path) else {
                return;
            };
            for entry in entries.flatten() {
                let path = entry.path();
                if path.is_dir() {
                    visit(&path, fragment, output);
                } else if path
                    .file_name()
                    .and_then(|name| name.to_str())
                    .is_some_and(|name| name.contains(fragment))
                {
                    output.push(path);
                }
            }
        }
        let mut output = Vec::new();
        visit(root, fragment, &mut output);
        output.sort();
        output
    }

    #[test]
    fn shutdown_keeps_current_hour_as_staging() {
        let root = test_root("open-hour-shutdown");
        let current_hour_ms = Utc::now().timestamp_millis().div_euclid(HOUR_MS) * HOUR_MS;
        let mut writer = DepthCompactArchiveWriter::open(&root, "BTCUSDT", 7).unwrap();

        writer.append(row(current_hour_ms + SECOND_MS)).unwrap();
        assert!(writer.shutdown().unwrap().is_none());

        assert!(staging_partition_path(&root, current_hour_ms).exists());
        let (gzip, manifest) = final_partition_paths(&root, current_hour_ms);
        assert!(!gzip.exists());
        assert!(!manifest.exists());
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn same_hour_restart_preserves_rows_until_next_hour() {
        let root = test_root("same-hour-restart");
        let current_hour_ms = Utc::now().timestamp_millis().div_euclid(HOUR_MS) * HOUR_MS;
        let mut first = DepthCompactArchiveWriter::open(&root, "BTCUSDT", 7).unwrap();
        first.append(row(current_hour_ms + SECOND_MS)).unwrap();
        assert!(first.shutdown().unwrap().is_none());

        let mut second = DepthCompactArchiveWriter::open(&root, "BTCUSDT", 7).unwrap();
        second.append(row(current_hour_ms + 2 * SECOND_MS)).unwrap();
        second
            .append(row(current_hour_ms + HOUR_MS + SECOND_MS))
            .unwrap();

        let (gzip, manifest) = final_partition_paths(&root, current_hour_ms);
        let (_, rows) = load_and_verify_partition(&gzip, &manifest).unwrap();
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].bucket_start_ms, current_hour_ms + SECOND_MS);
        assert_eq!(rows[1].bucket_start_ms, current_hour_ms + 2 * SECOND_MS);
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn compact_conflict_leaks_no_temp_files_and_does_not_pin_writer() {
        let root = test_root("conflict-isolation");
        let current_hour_ms = Utc::now().timestamp_millis().div_euclid(HOUR_MS) * HOUR_MS;
        let conflicted_hour_ms = current_hour_ms - 2 * HOUR_MS;
        let mut original = DepthCompactArchiveWriter::open(&root, "BTCUSDT", 7).unwrap();
        original
            .append(row(conflicted_hour_ms + SECOND_MS))
            .unwrap();
        assert!(original.shutdown().unwrap().is_some());

        let mut restarted = DepthCompactArchiveWriter::open(&root, "BTCUSDT", 7).unwrap();
        restarted
            .append(row(conflicted_hour_ms + 2 * SECOND_MS))
            .unwrap();
        let error = restarted
            .append(row(conflicted_hour_ms + HOUR_MS + SECOND_MS))
            .unwrap_err();

        assert!(
            error
                .to_string()
                .contains("immutable compact partition conflict")
        );
        assert!(files_with_fragment(&root, ".tmp").is_empty());
        assert!(restarted.active_staging_path().is_none());
        assert_eq!(files_with_fragment(&root, ".conflict-").len(), 1);

        restarted
            .append(row(conflicted_hour_ms + HOUR_MS + 2 * SECOND_MS))
            .expect("later compact rows continue after isolation");
        let _ = fs::remove_dir_all(root);
    }
}
