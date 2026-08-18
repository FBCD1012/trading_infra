use super::*;

pub(super) fn dispatch_archive(command: ArchiveGenerationCommand) -> anyhow::Result<()> {
    match command {
        ArchiveGenerationCommand::Plan {
            root,
            config,
            archive_root,
            run_id,
        } => {
            let plan = archive::plan_generation(&ArchiveOptions {
                root,
                config_path: config,
                archive_root,
                run_id,
            })?;
            println!("ENGINE GENERATION ARCHIVE PLAN");
            println!("generation: {}", plan.generation_id);
            println!("archive:    {}", plan.archive_path.display());
            println!("files:      {}", plan.file_count);
            println!("bytes:      {}", plan.total_bytes);
            println!("inventory:");
            for file in plan.files {
                println!("  {}  ({} bytes)", file.source, file.size);
            }
        }
        ArchiveGenerationCommand::Run {
            root,
            config,
            archive_root,
            run_id,
            start_after,
        } => {
            let options = ArchiveOptions {
                root,
                config_path: config,
                archive_root,
                run_id,
            };
            let result = archive::archive_generation(&options)?;
            println!("ENGINE GENERATION ARCHIVE VERIFIED");
            println!("generation: {}", result.generation_id);
            println!("archive:    {}", result.archive_path.display());
            println!("files:      {}", result.file_count);
            println!("bytes:      {}", result.total_bytes);
            println!("tarball:    {}", result.tarball_path.display());
            println!("sha256:     {}", result.tarball_sha256);
            if start_after {
                start_fresh_research(&options.root, &options.config_path)?;
            }
        }
        ArchiveGenerationCommand::Verify { archive } => {
            let verified = archive::verify_archive(&archive)?;
            println!("ENGINE GENERATION ARCHIVE VERIFIED");
            println!("generation: {}", verified.generation_id);
            println!("archive:    {}", verified.archive_path.display());
            println!("files:      {}", verified.file_count);
            println!("bytes:      {}", verified.total_bytes);
            println!("sha256:     {}", verified.tarball_sha256);
        }
    }
    Ok(())
}

pub(super) fn settlement_trace(
    id: String,
    config: String,
    database: Option<PathBuf>,
    json: bool,
) -> anyhow::Result<()> {
    let (database, busy_timeout_ms) = if let Some(database) = database {
        (database, Config::default().settlement.busy_timeout_ms)
    } else {
        let config = load_required_config(&config)?;
        (
            PathBuf::from(&config.settlement.database_path),
            config.settlement.busy_timeout_ms,
        )
    };
    let store = SqliteSettlementStore::open(&database, busy_timeout_ms)?;
    let report = load_trace(&store, &id)?;
    if json {
        println!("{}", serde_json::to_string_pretty(&report)?);
    } else {
        println!("{}", format_trace(&report));
    }

    Ok(())
}

pub(super) fn settlement_check(
    config: String,
    database: Option<PathBuf>,
    json: bool,
) -> anyhow::Result<()> {
    let (database, busy_timeout_ms) = if let Some(database) = database {
        (database, Config::default().settlement.busy_timeout_ms)
    } else {
        let config = load_required_config(&config)?;
        (
            PathBuf::from(&config.settlement.database_path),
            config.settlement.busy_timeout_ms,
        )
    };
    let store = SqliteSettlementStore::open(&database, busy_timeout_ms)?;
    let quick_check = store.integrity_check()?;
    if json {
        println!(
            "{}",
            serde_json::to_string_pretty(&serde_json::json!({
                "database": database,
                "quick_check": quick_check,
            }))?
        );
    } else {
        println!("SETTLEMENT INTEGRITY CHECK");
        println!("database={}", database.display());
        println!("quick_check={quick_check}");
    }

    Ok(())
}

pub(super) fn settlement_maintain(
    config: String,
    database: Option<PathBuf>,
    retention_days: u64,
    batch_size: u64,
    compact: bool,
) -> anyhow::Result<()> {
    anyhow::ensure!(retention_days > 0, "--retention-days must be positive");
    anyhow::ensure!(batch_size > 0, "--batch-size must be positive");
    let (database, busy_timeout_ms) = if let Some(database) = database {
        (database, Config::default().settlement.busy_timeout_ms)
    } else {
        let config = load_required_config(&config)?;
        (
            PathBuf::from(&config.settlement.database_path),
            config.settlement.busy_timeout_ms,
        )
    };
    let retention_ms = retention_days
        .checked_mul(86_400_000)
        .and_then(|value| i64::try_from(value).ok())
        .context("--retention-days is too large")?;
    let cutoff_ms = chrono::Utc::now()
        .timestamp_millis()
        .saturating_sub(retention_ms);
    let database_bytes = std::fs::metadata(&database)
        .with_context(|| format!("failed to stat {}", database.display()))?
        .len();

    println!("SETTLEMENT OFFLINE MAINTENANCE");
    println!("database={}", database.display());
    println!("requirement=stop all live services before running this command");
    if compact {
        println!(
            "compact=enabled required_free_bytes_at_least={} (approximately current database size)",
            database_bytes
        );
    } else {
        println!("compact=disabled (VACUUM will not run)");
    }

    let mut maintenance = SettlementMaintenance::open(&database, busy_timeout_ms)?;
    let indexes = maintenance.prepare_indexes()?;
    println!("indexes_created={}", indexes.created.join(","));

    let mut store = SqliteSettlementStore::open(&database, busy_timeout_ms)?;
    let mut tasks_deleted = 0_u64;
    let mut shadow_comparisons_deleted = 0_u64;
    loop {
        let batch = store.cleanup_acknowledged_before(cutoff_ms, batch_size)?;
        anyhow::ensure!(
            !batch.skipped_missing_indexes,
            "retention indexes are unavailable after offline preparation"
        );
        tasks_deleted = tasks_deleted.saturating_add(batch.tasks_deleted);
        shadow_comparisons_deleted =
            shadow_comparisons_deleted.saturating_add(batch.shadow_comparisons_deleted);
        println!(
            "cleanup_progress tasks_deleted={} shadow_deleted={}",
            tasks_deleted, shadow_comparisons_deleted
        );
        if !batch.more_remaining {
            break;
        }
    }
    drop(store);

    let quick_check = maintenance.integrity_check()?;
    println!("quick_check={quick_check}");
    let checkpoint = maintenance.checkpoint()?;
    println!(
        "checkpoint busy={} log_frames={} checkpointed_frames={}",
        checkpoint.busy_frames, checkpoint.log_frames, checkpoint.checkpointed_frames
    );
    if compact {
        maintenance.compact()?;
        println!("compact=completed");
    }

    Ok(())
}

fn start_fresh_research(root: &Path, config_path: &Path) -> anyhow::Result<()> {
    let root = std::fs::canonicalize(root)
        .with_context(|| format!("failed to resolve repository root {}", root.display()))?;
    let launcher = root.join("scripts/start_all_research.sh");
    anyhow::ensure!(
        launcher.is_file(),
        "fresh research launcher does not exist: {}",
        launcher.display()
    );
    println!("归档验证完成，正在启动新一轮研究：{}", launcher.display());
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        let error = std::process::Command::new("bash")
            .arg(&launcher)
            .arg("--config")
            .arg(config_path)
            .current_dir(&root)
            .exec();
        Err(error).with_context(|| format!("failed to execute {}", launcher.display()))
    }
    #[cfg(not(unix))]
    {
        let status = std::process::Command::new("bash")
            .arg(&launcher)
            .arg("--config")
            .arg(config_path)
            .current_dir(&root)
            .status()
            .with_context(|| format!("failed to execute {}", launcher.display()))?;
        anyhow::ensure!(status.success(), "fresh research launcher failed");
        Ok(())
    }
}
