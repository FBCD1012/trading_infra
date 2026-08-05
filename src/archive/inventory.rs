use std::{
    collections::BTreeSet,
    fs,
    path::{Component, Path, PathBuf},
    time::UNIX_EPOCH,
};

use anyhow::{Context, ensure};
use sha2::{Digest, Sha256};

use crate::config::Config;

use super::{ArchiveOptions, ArchivePlan, manifest::FileRecord};

#[derive(Debug)]
pub(crate) struct ResolvedOptions {
    pub root: PathBuf,
    pub config_path: PathBuf,
    pub archive_root: PathBuf,
    pub generation_id: String,
    pub config: Config,
}

#[derive(Clone, Copy)]
enum PathKind {
    File {
        rotations: bool,
        derived_pending: bool,
    },
    Template,
    Database,
}

pub(crate) fn resolve_options(options: &ArchiveOptions) -> anyhow::Result<ResolvedOptions> {
    let root = fs::canonicalize(&options.root).with_context(|| {
        format!(
            "failed to resolve repository root {}",
            options.root.display()
        )
    })?;
    ensure!(root.is_dir(), "repository root is not a directory");
    let archive_root = safe_path(&root, &root.join(&options.archive_root))?;
    let config_path = safe_path(&root, &root.join(&options.config_path))?;
    ensure!(
        config_path.is_file(),
        "config path is not a regular file: {}",
        config_path.display()
    );
    let config = Config::load(&config_path)?;
    let generation_id = validate_generation_id(options.run_id.as_deref())?;
    Ok(ResolvedOptions {
        root,
        config_path,
        archive_root,
        generation_id,
        config,
    })
}

pub(crate) fn build_plan(resolved: &ResolvedOptions) -> anyhow::Result<ArchivePlan> {
    let inventory = build_inventory(resolved)?;
    let files = snapshot(&resolved.root, &inventory)?;
    Ok(ArchivePlan {
        generation_id: resolved.generation_id.clone(),
        archive_path: resolved.archive_root.join(&resolved.generation_id),
        file_count: files.len(),
        total_bytes: files.iter().map(|file| file.size).sum(),
        files,
    })
}

pub(crate) fn database_path(resolved: &ResolvedOptions) -> anyhow::Result<PathBuf> {
    safe_candidate(resolved, &resolved.config.settlement.database_path)
}

fn build_inventory(resolved: &ResolvedOptions) -> anyhow::Result<Vec<PathBuf>> {
    let config = &resolved.config;
    let mut specs: Vec<(&str, PathKind)> = vec![
        (&config.governance.state_path, file(false, false)),
        (
            &config.research_outputs.alpha_context_edge_report_template,
            PathKind::Template,
        ),
        (
            &config.research_outputs.microstructure_edge_report_template,
            PathKind::Template,
        ),
        (
            &config
                .research_outputs
                .microstructure_asof_reversal_report_template,
            PathKind::Template,
        ),
        (
            &config.research_outputs.three_state_backtest_report_template,
            PathKind::Template,
        ),
        (
            &config.research_outputs.ten_minute_pricing_report_template,
            PathKind::Template,
        ),
        (
            &config.research_outputs.poly_two_leg_report_template,
            PathKind::Template,
        ),
        (
            &config.research_outputs.forward_edge_report_template,
            PathKind::Template,
        ),
        (
            &config
                .research_outputs
                .forward_asof_reversal_report_template,
            PathKind::Template,
        ),
        (
            &config.research_outputs.forward_edge_state_path,
            file(false, false),
        ),
        (&config.polymarket.output_csv_path, file(true, false)),
        (&config.polymarket.latest_quotes_path, file(false, false)),
        (
            &config.polymarket.research_context_csv_path,
            file(true, false),
        ),
        (&config.liquidity.wall_state_path, file(false, false)),
        (
            &config.cross_market_probability.signals_csv_path,
            file(true, false),
        ),
        (
            &config.cross_market_probability.pending_path,
            file(false, false),
        ),
        (&config.settlement.database_path, PathKind::Database),
        (&config.ten_minute_pricing.samples_path, file(true, false)),
        (&config.ten_minute_pricing.markouts_path, file(true, false)),
        (&config.ten_minute_pricing.pending_path, file(false, false)),
        (
            &config.poly_two_leg_research.samples_path,
            file(true, false),
        ),
        (
            &config.poly_two_leg_research.markouts_path,
            file(true, false),
        ),
        (
            &config.poly_two_leg_research.pending_path,
            file(false, false),
        ),
        (
            &config.poly_two_leg_research.markov_model_path,
            file(false, false),
        ),
        (
            &config.poly_two_leg_research.fusion_model_path,
            file(false, false),
        ),
        (
            &config.poly_two_leg_research.governance.state_path,
            file(false, false),
        ),
        (
            &config.ten_minute_candidate_mining.state_path,
            file(false, false),
        ),
        (
            &config.ten_minute_candidate_mining.report_template,
            PathKind::Template,
        ),
        (
            &config.ten_minute_candidate_mining.fair_model_path,
            file(false, false),
        ),
        (&config.microstructure_freeze.state_path, file(false, false)),
        (
            &config.microstructure_freeze.report_template,
            PathKind::Template,
        ),
        (
            &config.alert.alpha_paper_settlement_csv_path,
            file(true, true),
        ),
        (&config.alert.decision_log_path, file(true, false)),
        (
            &config.alert.liquidity_readiness_log_path,
            file(true, false),
        ),
        (&config.alert.alpha_shadow_log_path, file(true, false)),
        (
            &config.alert.alpha_context_markouts_csv_path,
            file(true, true),
        ),
        (
            &config.alert.alpha_event_liquidity_tape_csv_path,
            file(true, false),
        ),
        (
            &config.alert.alpha_event_liquidity_summary_csv_path,
            file(true, false),
        ),
        (
            &config.alert.microstructure_time_windows_csv_path,
            file(true, false),
        ),
        (&config.alert.depth_delta_tape_csv_path, file(true, false)),
        (
            &config.alert.shadow_queue_orders_csv_path,
            file(true, false),
        ),
        (
            &config.alert.microstructure_state_samples_csv_path,
            file(true, false),
        ),
        (
            &config.alert.depth_behavior_windows_csv_path,
            file(true, false),
        ),
        (
            &config.alert.microstructure_markouts_csv_path,
            file(true, true),
        ),
    ];
    specs.extend([
        ("logs/current_liquidity_health.json", file(false, false)),
        ("logs/current_liquidity_snapshot.json", file(false, false)),
    ]);

    let mut inventory = BTreeSet::new();
    for (raw, kind) in specs {
        let path = safe_candidate(resolved, raw)?;
        match kind {
            PathKind::Template => add_template_matches(&path, &mut inventory)?,
            PathKind::Database => {
                add_regular_file(&path, &mut inventory)?;
                add_regular_file(
                    Path::new(&format!("{}-wal", path.display())),
                    &mut inventory,
                )?;
                add_regular_file(
                    Path::new(&format!("{}-shm", path.display())),
                    &mut inventory,
                )?;
            }
            PathKind::File {
                rotations,
                derived_pending,
            } => {
                add_regular_file(&path, &mut inventory)?;
                if rotations {
                    add_rotations(&path, &mut inventory)?;
                }
                if derived_pending {
                    add_regular_file(
                        Path::new(&format!("{}.pending.json", path.display())),
                        &mut inventory,
                    )?;
                }
            }
        }
    }
    Ok(inventory.into_iter().collect())
}

const fn file(rotations: bool, derived_pending: bool) -> PathKind {
    PathKind::File {
        rotations,
        derived_pending,
    }
}

fn safe_candidate(resolved: &ResolvedOptions, raw: &str) -> anyhow::Result<PathBuf> {
    let raw_path = Path::new(raw);
    let joined = if raw_path.is_absolute() {
        raw_path.to_path_buf()
    } else {
        resolved.root.join(raw_path)
    };
    let path = safe_path(&resolved.root, &joined)?;
    ensure!(
        !path.starts_with(&resolved.archive_root),
        "research path overlaps archive destination: {raw}"
    );
    Ok(path)
}

fn safe_path(root: &Path, candidate: &Path) -> anyhow::Result<PathBuf> {
    let normalized = normalize(candidate)?;
    if let Ok(relative) = normalized.strip_prefix(root) {
        reject_symlink_components(root, relative, candidate)?;
    }
    if let Ok(metadata) = fs::symlink_metadata(&normalized) {
        ensure!(
            !metadata.file_type().is_symlink(),
            "archive path contains a symlink: {}",
            candidate.display()
        );
    }
    let path = if normalized.exists() {
        fs::canonicalize(&normalized)?
    } else {
        normalized
    };
    ensure!(
        path.starts_with(root),
        "archive path escapes repository: {}",
        candidate.display()
    );
    reject_symlink_components(root, path.strip_prefix(root)?, candidate)?;
    if path.exists() {
        ensure!(
            path.is_file() || path.is_dir(),
            "archive path is not a regular filesystem entry: {}",
            path.display()
        );
    }
    Ok(path)
}

fn reject_symlink_components(root: &Path, relative: &Path, candidate: &Path) -> anyhow::Result<()> {
    let mut probe = root.to_path_buf();
    for part in relative.components() {
        probe.push(part.as_os_str());
        match fs::symlink_metadata(&probe) {
            Ok(metadata) => ensure!(
                !metadata.file_type().is_symlink(),
                "archive path contains a symlink: {}",
                candidate.display()
            ),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => break,
            Err(error) => return Err(error.into()),
        }
    }
    Ok(())
}

fn normalize(path: &Path) -> anyhow::Result<PathBuf> {
    let mut normalized = PathBuf::new();
    for component in path.components() {
        match component {
            Component::Prefix(prefix) => normalized.push(prefix.as_os_str()),
            Component::RootDir => normalized.push(component.as_os_str()),
            Component::CurDir => {}
            Component::ParentDir => {
                ensure!(normalized.pop(), "path escapes filesystem root");
            }
            Component::Normal(part) => normalized.push(part),
        }
    }
    Ok(normalized)
}

fn add_regular_file(path: &Path, inventory: &mut BTreeSet<PathBuf>) -> anyhow::Result<()> {
    if !path.exists() {
        return Ok(());
    }
    let metadata = fs::symlink_metadata(path)?;
    ensure!(
        metadata.file_type().is_file() && !metadata.file_type().is_symlink(),
        "research path must be a regular non-symlink file: {}",
        path.display()
    );
    inventory.insert(path.to_path_buf());
    Ok(())
}

fn add_rotations(path: &Path, inventory: &mut BTreeSet<PathBuf>) -> anyhow::Result<()> {
    let Some(parent) = path.parent().filter(|parent| parent.exists()) else {
        return Ok(());
    };
    let Some(active_name) = path.file_name().and_then(|name| name.to_str()) else {
        anyhow::bail!("research filename is not UTF-8: {}", path.display());
    };
    let prefix = format!("{active_name}.");
    for entry in fs::read_dir(parent)? {
        let entry = entry?;
        let name = entry.file_name();
        let Some(name) = name.to_str() else {
            continue;
        };
        let Some(suffix) = name.strip_prefix(&prefix) else {
            continue;
        };
        let number = suffix.strip_suffix(".gz").unwrap_or(suffix);
        if !number.is_empty() && number.bytes().all(|byte| byte.is_ascii_digit()) {
            add_regular_file(&entry.path(), inventory)?;
        }
    }
    Ok(())
}

fn add_template_matches(template: &Path, inventory: &mut BTreeSet<PathBuf>) -> anyhow::Result<()> {
    let Some(parent) = template.parent().filter(|parent| parent.exists()) else {
        return Ok(());
    };
    let name = template
        .file_name()
        .and_then(|name| name.to_str())
        .context("template filename is not UTF-8")?;
    if !name.contains('{') {
        return add_regular_file(template, inventory);
    }
    for entry in fs::read_dir(parent)? {
        let entry = entry?;
        let Some(candidate) = entry.file_name().to_str().map(str::to_owned) else {
            continue;
        };
        if template_matches(name, &candidate) {
            add_regular_file(&entry.path(), inventory)?;
        }
    }
    Ok(())
}

fn template_matches(template: &str, candidate: &str) -> bool {
    let mut literals = Vec::new();
    let mut cursor = 0;
    while let Some(open) = template[cursor..].find('{').map(|index| cursor + index) {
        let Some(close) = template[open + 1..].find('}').map(|index| open + 1 + index) else {
            return false;
        };
        literals.push(&template[cursor..open]);
        cursor = close + 1;
    }
    literals.push(&template[cursor..]);
    let mut remaining = candidate;
    for (index, literal) in literals.iter().enumerate() {
        if index == 0 {
            let Some(stripped) = remaining.strip_prefix(literal) else {
                return false;
            };
            remaining = stripped;
        } else if index + 1 == literals.len() {
            return remaining.ends_with(literal);
        } else if let Some(position) = remaining.find(literal) {
            remaining = &remaining[position + literal.len()..];
        } else {
            return false;
        }
    }
    remaining.is_empty()
}

fn snapshot(root: &Path, inventory: &[PathBuf]) -> anyhow::Result<Vec<FileRecord>> {
    inventory
        .iter()
        .map(|path| {
            let metadata = fs::metadata(path)?;
            let mtime_ns = metadata
                .modified()?
                .duration_since(UNIX_EPOCH)
                .context("file modification time predates Unix epoch")?
                .as_nanos()
                .try_into()
                .context("file modification time is too large")?;
            Ok(FileRecord {
                source: path
                    .strip_prefix(root)?
                    .to_string_lossy()
                    .replace('\\', "/"),
                size: metadata.len(),
                mtime_ns,
                sha256: hash_file(path)?,
            })
        })
        .collect()
}

pub(crate) fn hash_file(path: &Path) -> anyhow::Result<String> {
    let mut file =
        fs::File::open(path).with_context(|| format!("failed to hash {}", path.display()))?;
    let mut digest = Sha256::new();
    std::io::copy(&mut file, &mut digest)?;
    Ok(format!("{:x}", digest.finalize()))
}

fn validate_generation_id(run_id: Option<&str>) -> anyhow::Result<String> {
    let generation_id = run_id
        .map(str::to_owned)
        .unwrap_or_else(|| chrono::Utc::now().format("%Y%m%dT%H%M%SZ").to_string());
    ensure!(
        !generation_id.is_empty()
            && generation_id.len() <= 128
            && generation_id != "."
            && generation_id != ".."
            && generation_id
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'-')),
        "generation id must use only letters, digits, dot, underscore, or hyphen"
    );
    Ok(generation_id)
}

#[cfg(test)]
mod tests {
    use super::template_matches;

    #[test]
    fn template_matching_requires_all_literal_segments() {
        assert!(template_matches(
            "edge_{window_start}_{window_end}.json",
            "edge_1_2.json"
        ));
        assert!(!template_matches(
            "edge_{window_start}_{window_end}.json",
            "edge_1.csv"
        ));
    }
}
