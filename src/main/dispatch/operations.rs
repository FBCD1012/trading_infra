use super::*;
use std::{thread, time::Duration};
use trading_infra::observability::{
    ObservabilityFollower, ObservabilityQuery, doctor_observability, module_health_status,
    query_events, read_health_snapshots,
};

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

pub(super) fn trace(command: TraceCommand) -> anyhow::Result<()> {
    match command {
        TraceCommand::Status {
            directory,
            session,
            json,
        } => {
            let status = module_health_status(&directory, session.as_deref())?;
            let mut writers = read_health_snapshots(&directory).unwrap_or_default();
            if let Some(session) = session.as_deref() {
                writers.retain(|writer| writer.session_id == session);
            }
            if json {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&serde_json::json!({
                        "modules": status,
                        "writers": writers,
                    }))?
                );
            } else {
                println!("OBSERVABILITY STATUS");
                for writer in writers {
                    println!(
                        "writer={} service={} run={} queued={} dropped_debug_trace={} dropped_critical={} disk_available_bytes={}",
                        if !writer.writer_state.is_empty() {
                            &writer.writer_state
                        } else if writer.writer_healthy {
                            "HEALTHY"
                        } else {
                            "UNAVAILABLE"
                        },
                        writer.service,
                        writer.run_id,
                        writer.queued_events,
                        writer.dropped_debug_trace,
                        writer.dropped_critical,
                        writer
                            .disk_available_bytes
                            .map(|value| value.to_string())
                            .unwrap_or_else(|| "unknown".to_owned())
                    );
                }
                for module in status {
                    println!(
                        "{} · {} · {} · {} · {} · errors={}",
                        module.service,
                        module.module,
                        module.state.as_deref().unwrap_or("UNKNOWN"),
                        module.last_event_code,
                        module.last_event_at,
                        module.error_count
                    );
                }
            }
        }
        TraceCommand::Query {
            directory,
            session,
            run,
            module,
            window,
            event,
            event_code,
            since,
            until,
            limit,
            json,
        } => {
            let events = query_events(
                &directory,
                &ObservabilityQuery {
                    session_id: session,
                    run_id: run,
                    module,
                    window_id: window,
                    event_id: event,
                    event_code,
                    since,
                    until,
                    limit,
                },
            )?;
            if json {
                println!("{}", serde_json::to_string_pretty(&events)?);
            } else {
                for event in events {
                    println!(
                        "{} · {} · {} · {} · {}",
                        event.timestamp, event.level, event.module, event.event_code, event.message
                    );
                }
            }
        }
        TraceCommand::Doctor { directory, json } => {
            let report = doctor_observability(&directory)?;
            if json {
                println!("{}", serde_json::to_string_pretty(&report)?);
            } else {
                println!("OBSERVABILITY DOCTOR");
                println!("healthy={}", report.healthy);
                println!("directory={}", report.directory.display());
                println!("directory_writable={}", report.directory_writable);
                println!(
                    "health_snapshot_readable={}",
                    report.health_snapshot_readable
                );
                println!(
                    "writer_snapshots={}\nunhealthy_writers={}\nrotation_error_writers={}\ndropped_critical={}\nregistered_modules={}\nactive_files={}\nstale_active_files={}",
                    report.writer_snapshots,
                    report.unhealthy_writers,
                    report.rotation_error_writers,
                    report.dropped_critical,
                    report.registered_modules,
                    report.active_files,
                    report.stale_active_files.len()
                );
                println!("event_files={}", report.event_files);
                println!("gzip_files_checked={}", report.gzip_files_checked);
                println!(
                    "corrupt_gzip_files={}\nincomplete_rotation_files={}\nmissing_rotation_archives={}",
                    report.corrupt_gzip_files.len(),
                    report.incomplete_rotation_files.len(),
                    report.missing_rotation_archives.len()
                );
            }
            anyhow::ensure!(report.healthy, "observability doctor found failures");
        }
        TraceCommand::Follow { directory, session } => {
            let session = session.or_else(|| std::env::var("TRADING_SESSION_ID").ok());
            let query = ObservabilityQuery {
                session_id: session,
                ..ObservabilityQuery::default()
            };
            let mut follower = ObservabilityFollower::new(directory);
            loop {
                let events = follower.poll(&query)?;
                for event in events {
                    let is_state = event.event_code.starts_with("module.")
                        || event.event_code.ends_with(".recovered")
                        || event.event_code.ends_with(".degraded")
                        || event.event_code.ends_with(".unavailable");
                    if is_state || matches!(event.level.as_str(), "WARN" | "ERROR") {
                        println!(
                            "{} · {} · {} · {}",
                            event.timestamp, event.module, event.event_code, event.message
                        );
                    }
                }
                thread::sleep(Duration::from_millis(250));
            }
        }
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
