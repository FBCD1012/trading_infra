use std::{
    collections::HashSet,
    fs,
    path::{Component, Path, PathBuf},
    process::Command,
};

use anyhow::{Context, ensure};
use chrono::Utc;
use serde::{Deserialize, Serialize};

use crate::config::{Config, SettlementLane, SettlementLaneMode};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LegacyPendingFile {
    pub lane: SettlementLane,
    pub path: PathBuf,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ArchivedLegacyPendingFile {
    pub lane: SettlementLane,
    pub source_path: PathBuf,
    pub archived_name: PathBuf,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LegacyPendingArchive {
    pub run_dir: PathBuf,
    pub archive_path: PathBuf,
    pub event_path: PathBuf,
    pub files: Vec<ArchivedLegacyPendingFile>,
}

#[derive(Debug, Serialize)]
struct ArchiveOpsEvent<'a> {
    event: &'static str,
    created_at: chrono::DateTime<Utc>,
    archive_path: &'a Path,
    files: &'a [ArchivedLegacyPendingFile],
}

pub fn known_legacy_pending_files(config: &Config) -> Vec<LegacyPendingFile> {
    vec![
        LegacyPendingFile {
            lane: SettlementLane::TenMinutePricing,
            path: PathBuf::from(&config.ten_minute_pricing.pending_path),
        },
        LegacyPendingFile {
            lane: SettlementLane::PolyTwoLeg,
            path: PathBuf::from(&config.poly_two_leg_research.pending_path),
        },
        LegacyPendingFile {
            lane: SettlementLane::CrossMarketProbability,
            path: PathBuf::from(&config.cross_market_probability.pending_path),
        },
        LegacyPendingFile {
            lane: SettlementLane::AlphaContext,
            path: PathBuf::from(format!(
                "{}.pending.json",
                config.alert.alpha_context_markouts_csv_path
            )),
        },
        LegacyPendingFile {
            lane: SettlementLane::AlphaPaper,
            path: PathBuf::from(format!(
                "{}.pending.json",
                config.alert.alpha_paper_settlement_csv_path
            )),
        },
        LegacyPendingFile {
            lane: SettlementLane::Microstructure,
            path: PathBuf::from(format!(
                "{}.pending.json",
                config.alert.microstructure_markouts_csv_path
            )),
        },
    ]
}

pub fn archive_kernel_legacy_pending_files(
    config: &Config,
    runtime_resets_dir: &Path,
    run_id: &str,
) -> anyhow::Result<Option<LegacyPendingArchive>> {
    validate_run_id(run_id)?;
    let selected = known_legacy_pending_files(config)
        .into_iter()
        .filter(|file| config.settlement.mode(file.lane) == SettlementLaneMode::Kernel)
        .collect::<Vec<_>>();
    validate_explicit_sources(&selected)?;
    let existing = selected
        .into_iter()
        .filter(|file| file.path.exists())
        .collect::<Vec<_>>();
    if existing.is_empty() {
        return Ok(None);
    }

    let run_dir = runtime_resets_dir.join(run_id);
    fs::create_dir_all(runtime_resets_dir).with_context(|| {
        format!(
            "failed to create settlement runtime reset directory {}",
            runtime_resets_dir.display()
        )
    })?;
    fs::create_dir(&run_dir).with_context(|| {
        format!(
            "failed to create archive run directory {}",
            run_dir.display()
        )
    })?;

    let mut files = Vec::with_capacity(existing.len());
    for source in &existing {
        let source_name = source
            .path
            .file_name()
            .and_then(|name| name.to_str())
            .with_context(|| format!("invalid pending file name {}", source.path.display()))?;
        let archived_name = PathBuf::from(format!("{}-{source_name}", source.lane.as_str()));
        let destination = run_dir.join(&archived_name);
        fs::copy(&source.path, &destination).with_context(|| {
            format!(
                "failed to copy legacy pending file {} to {}",
                source.path.display(),
                destination.display()
            )
        })?;
        ensure!(
            fs::read(&source.path)? == fs::read(&destination)?,
            "copied pending file did not verify: {}",
            source.path.display()
        );
        files.push(ArchivedLegacyPendingFile {
            lane: source.lane,
            source_path: source.path.clone(),
            archived_name,
        });
    }

    let archive_path = run_dir.join("legacy-pending.tar.gz");
    create_and_verify_archive(&run_dir, &archive_path, &files)?;
    let event_path = run_dir.join("archive-event.json");
    let event = ArchiveOpsEvent {
        event: "legacy_pending_archive_verified",
        created_at: Utc::now(),
        archive_path: &archive_path,
        files: &files,
    };
    fs::write(&event_path, serde_json::to_vec_pretty(&event)?)
        .with_context(|| format!("failed to write archive event {}", event_path.display()))?;

    let mut removed: Vec<ArchivedLegacyPendingFile> = Vec::new();
    for file in &files {
        if let Err(error) = fs::remove_file(&file.source_path) {
            for restored in &removed {
                let source_copy = run_dir.join(&restored.archived_name);
                let _ = fs::copy(source_copy, &restored.source_path);
            }
            return Err(error).with_context(|| {
                format!(
                    "failed to remove archived pending file {}",
                    file.source_path.display()
                )
            });
        }
        removed.push(file.clone());
    }

    Ok(Some(LegacyPendingArchive {
        run_dir,
        archive_path,
        event_path,
        files,
    }))
}

fn validate_run_id(run_id: &str) -> anyhow::Result<()> {
    ensure!(!run_id.is_empty(), "archive run id is empty");
    let mut components = Path::new(run_id).components();
    ensure!(
        matches!(components.next(), Some(Component::Normal(_))) && components.next().is_none(),
        "archive run id must be one safe path component"
    );
    ensure!(
        run_id
            .chars()
            .all(|character| character.is_ascii_alphanumeric() || matches!(character, '-' | '_')),
        "archive run id contains unsafe characters"
    );
    Ok(())
}

fn validate_explicit_sources(sources: &[LegacyPendingFile]) -> anyhow::Result<()> {
    let mut unique = HashSet::new();
    for source in sources {
        let raw = source.path.to_string_lossy();
        ensure!(!raw.trim().is_empty(), "legacy pending path is empty");
        ensure!(
            !raw.chars()
                .any(|character| matches!(character, '*' | '?' | '[' | ']')),
            "legacy pending path cannot contain a glob: {}",
            source.path.display()
        );
        ensure!(
            unique.insert(source.path.clone()),
            "duplicate legacy pending path: {}",
            source.path.display()
        );
        if source.path.exists() {
            ensure!(
                source.path.is_file(),
                "legacy pending path is not a file: {}",
                source.path.display()
            );
        }
    }
    Ok(())
}

fn create_and_verify_archive(
    run_dir: &Path,
    archive_path: &Path,
    files: &[ArchivedLegacyPendingFile],
) -> anyhow::Result<()> {
    let status = Command::new("tar")
        .arg("-czf")
        .arg(archive_path)
        .arg("-C")
        .arg(run_dir)
        .args(files.iter().map(|file| &file.archived_name))
        .status()
        .context("failed to start tar for legacy pending archive")?;
    ensure!(
        status.success(),
        "tar failed to create legacy pending archive"
    );

    let output = Command::new("tar")
        .arg("-tzf")
        .arg(archive_path)
        .output()
        .context("failed to verify legacy pending archive")?;
    ensure!(
        output.status.success(),
        "tar failed to read legacy pending archive"
    );
    let entries = String::from_utf8(output.stdout).context("tar listing was not UTF-8")?;
    let archived_names = entries.lines().collect::<HashSet<_>>();
    for file in files {
        let expected = file
            .archived_name
            .to_str()
            .context("archived pending name was not UTF-8")?;
        ensure!(
            archived_names.contains(expected),
            "verified archive is missing {expected}"
        );
    }
    Ok(())
}
