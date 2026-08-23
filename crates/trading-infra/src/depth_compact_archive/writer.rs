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
            Err(error) => {
                self.active = Some(active);
                Err(error)
            }
        }
    }
}
