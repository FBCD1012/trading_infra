use std::{
    fs::{self, File},
    path::{Path, PathBuf},
};

use crate::research::oos_kernel::sha256_prefixed;
use crate::research::ten_minute_m2::{
    M2_DATASET_SCHEMA_VERSION, M2DatasetConfig, build_m2_dataset,
};
use anyhow::{Context, ensure};

use super::{
    M4Dataset, M4DatasetConfig, M4SourceFile, M4SourceProvenance, build_m4_dataset_from_m2_rows,
    validate_m4_dataset,
};

const SNAPSHOT_DIRECTORY: &str = "m4_source_snapshot";
const MARKOUT_SNAPSHOT: &str = "m4_source_snapshot/markouts.csv";
const MICROSTRUCTURE_SNAPSHOT: &str = "m4_source_snapshot/microstructure.csv";
const DATASET_FILE: &str = "m4_dataset.json";

pub fn build_m4_dataset_from_sources(
    markouts: &Path,
    microstructure: &Path,
    output_dir: &Path,
    config: &M4DatasetConfig,
) -> anyhow::Result<M4Dataset> {
    ensure!(
        config.max_markout_lag_ms >= 0
            && config.max_snapshot_age_ms >= 0
            && config.max_m0_anchor_delay_ms >= 0,
        "M4 dataset tolerances must be non-negative"
    );
    let initial_markouts = hash_nonempty_file(markouts)?;
    let initial_microstructure = hash_nonempty_file(microstructure)?;
    ensure_output_is_empty(output_dir)?;

    let snapshot_dir = output_dir.join(SNAPSHOT_DIRECTORY);
    fs::create_dir_all(&snapshot_dir)
        .with_context(|| format!("failed to create {}", snapshot_dir.display()))?;
    let markout_snapshot = output_dir.join(MARKOUT_SNAPSHOT);
    let microstructure_snapshot = output_dir.join(MICROSTRUCTURE_SNAPSHOT);
    copy_and_sync(markouts, &markout_snapshot)?;
    copy_and_sync(microstructure, &microstructure_snapshot)?;

    let final_markouts = hash_nonempty_file(markouts)?;
    let final_microstructure = hash_nonempty_file(microstructure)?;
    let copied_markouts = hash_nonempty_file(&markout_snapshot)?;
    let copied_microstructure = hash_nonempty_file(&microstructure_snapshot)?;
    ensure!(
        initial_markouts == final_markouts && initial_markouts == copied_markouts,
        "M4 markout source changed while snapshotting"
    );
    ensure!(
        initial_microstructure == final_microstructure
            && initial_microstructure == copied_microstructure,
        "M4 microstructure source changed while snapshotting"
    );

    let m2_config = M2DatasetConfig {
        max_markout_lag_ms: config.max_markout_lag_ms,
        max_snapshot_age_ms: config.max_snapshot_age_ms,
        max_m0_anchor_delay_ms: config.max_m0_anchor_delay_ms,
    };
    let m2 = build_m2_dataset(&markout_snapshot, &microstructure_snapshot, &m2_config)?;
    ensure!(
        m2.manifest.schema_version == M2_DATASET_SCHEMA_VERSION,
        "unexpected M2 source dataset schema"
    );
    let source = M4SourceProvenance {
        source_m2_schema_version: M2_DATASET_SCHEMA_VERSION.to_string(),
        max_markout_lag_ms: config.max_markout_lag_ms,
        max_snapshot_age_ms: config.max_snapshot_age_ms,
        max_m0_anchor_delay_ms: config.max_m0_anchor_delay_ms,
        markouts: source_file(markouts, MARKOUT_SNAPSHOT, &copied_markouts),
        microstructure: source_file(
            microstructure,
            MICROSTRUCTURE_SNAPSHOT,
            &copied_microstructure,
        ),
    };
    let dataset = build_m4_dataset_from_m2_rows(&m2.rows, source)?;
    persist_m4_dataset_atomic(&output_dir.join(DATASET_FILE), &dataset)?;
    Ok(dataset)
}

pub fn verify_m4_source_snapshot(
    output_dir: &Path,
    source: &M4SourceProvenance,
) -> anyhow::Result<()> {
    for file in [&source.markouts, &source.microstructure] {
        let original = hash_nonempty_file(&file.original_path)?;
        let snapshot = hash_nonempty_file(&output_dir.join(&file.snapshot_path))?;
        ensure!(
            original == snapshot && snapshot.sha256 == file.sha256 && snapshot.bytes == file.bytes,
            "M4 source or snapshot identity changed for {}",
            file.original_path.display()
        );
    }
    Ok(())
}

pub fn persist_m4_dataset_atomic(path: &Path, dataset: &M4Dataset) -> anyhow::Result<()> {
    validate_m4_dataset(dataset)?;
    trading_infra::storage::atomic_json::write_pretty_durable(path, dataset)
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct FileIdentity {
    sha256: String,
    bytes: u64,
}

fn hash_nonempty_file(path: &Path) -> anyhow::Result<FileIdentity> {
    let bytes = fs::read(path).with_context(|| format!("failed to read {}", path.display()))?;
    ensure!(
        !bytes.is_empty(),
        "M4 source file is empty: {}",
        path.display()
    );
    Ok(FileIdentity {
        sha256: sha256_prefixed(&bytes),
        bytes: bytes.len() as u64,
    })
}

fn ensure_output_is_empty(output_dir: &Path) -> anyhow::Result<()> {
    if output_dir.exists() {
        ensure!(
            output_dir.is_dir(),
            "M4 output path is not a directory: {}",
            output_dir.display()
        );
        ensure!(
            fs::read_dir(output_dir)?.next().is_none(),
            "refusing to write M4 artifacts into non-empty output directory {}",
            output_dir.display()
        );
    }
    Ok(())
}

fn copy_and_sync(source: &Path, destination: &Path) -> anyhow::Result<()> {
    fs::copy(source, destination).with_context(|| {
        format!(
            "failed to copy M4 source {} to {}",
            source.display(),
            destination.display()
        )
    })?;
    File::open(destination)
        .with_context(|| format!("failed to open {} for sync", destination.display()))?
        .sync_all()
        .with_context(|| format!("failed to sync {}", destination.display()))?;
    Ok(())
}

fn source_file(original: &Path, snapshot: &str, identity: &FileIdentity) -> M4SourceFile {
    M4SourceFile {
        original_path: original.to_path_buf(),
        snapshot_path: PathBuf::from(snapshot),
        sha256: identity.sha256.clone(),
        bytes: identity.bytes,
    }
}
