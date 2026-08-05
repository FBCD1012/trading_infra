use std::{
    path::{Path, PathBuf},
    process::Command,
};

use anyhow::{Context, ensure};
use rusqlite::{Connection, OpenFlags};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WriterProcess {
    pub pid: u32,
    pub command: String,
    pub cwd: Option<PathBuf>,
}

pub(crate) fn assert_project_idle(root: &Path) -> anyhow::Result<()> {
    let writers = find_project_writers(root)?;
    ensure!(
        writers.is_empty(),
        "project research writers are still running: {}",
        writers
            .iter()
            .map(|writer| format!(
                "pid={} command={} cwd={}",
                writer.pid,
                writer.command,
                writer
                    .cwd
                    .as_deref()
                    .map(|path| path.display().to_string())
                    .unwrap_or_else(|| "?".into())
            ))
            .collect::<Vec<_>>()
            .join("; ")
    );
    Ok(())
}

pub(crate) fn quick_check_sqlite(path: &Path) -> anyhow::Result<()> {
    if !path.exists() {
        return Ok(());
    }
    let connection = Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .with_context(|| format!("SQLite integrity check could not open {}", path.display()))?;
    let result: String = connection
        .query_row("PRAGMA quick_check", [], |row| row.get(0))
        .with_context(|| format!("SQLite quick_check failed for {}", path.display()))?;
    ensure!(
        result == "ok",
        "SQLite quick_check failed for {}: {result}",
        path.display()
    );
    Ok(())
}

fn find_project_writers(root: &Path) -> anyhow::Result<Vec<WriterProcess>> {
    let output = Command::new("lsof")
        .arg("-FnPca")
        .output()
        .context("cannot inspect running processes safely")?;
    ensure!(output.status.success(), "process inspection failed");
    let stdout = String::from_utf8(output.stdout).context("lsof output was not UTF-8")?;
    Ok(parse_writer_processes(&stdout, std::process::id(), root))
}

fn parse_writer_processes(stdout: &str, archive_pid: u32, root: &Path) -> Vec<WriterProcess> {
    let mut writers: Vec<WriterProcess> = Vec::new();
    let mut pid = None;
    let mut command = None;
    let mut descriptor = None;
    let mut access = None;
    let mut cwd = None;
    for line in stdout.lines() {
        match line.as_bytes().first().copied() {
            Some(b'p') => {
                pid = line[1..].parse::<u32>().ok();
                command = None;
                descriptor = None;
                access = None;
                cwd = None;
            }
            Some(b'c') => command = Some(line[1..].to_owned()),
            Some(b'f') => {
                descriptor = Some(line[1..].to_owned());
                access = None;
            }
            Some(b'a') => access = Some(line[1..].trim().to_owned()),
            Some(b'n') => {
                let path = PathBuf::from(&line[1..]);
                if descriptor.as_deref() == Some("cwd") {
                    cwd = Some(path.clone());
                }
                let Some(process_pid) = pid else {
                    continue;
                };
                let current_command = command.clone().unwrap_or_default();
                let owns_root_cwd = descriptor.as_deref() == Some("cwd") && path.starts_with(root);
                let writes_under_root =
                    matches!(access.as_deref(), Some("w" | "u")) && path.starts_with(root);
                if process_pid != archive_pid
                    && looks_like_writer(&current_command)
                    && (owns_root_cwd || writes_under_root)
                    && !writers.iter().any(|writer| writer.pid == process_pid)
                {
                    writers.push(WriterProcess {
                        pid: process_pid,
                        command: current_command,
                        cwd: cwd.clone(),
                    });
                }
            }
            _ => {}
        }
    }
    writers
}

fn looks_like_writer(command: &str) -> bool {
    command == "trading_system"
        || command == "trading-system"
        || command.starts_with("trading_system")
        || command.starts_with("trading-system")
}

#[cfg(test)]
mod tests {
    use super::parse_writer_processes;

    #[test]
    fn runtime_outside_repository_is_still_an_active_archive_writer() {
        let lsof = concat!(
            "p4242\n",
            "ctrading_system\n",
            "fcwd\n",
            "a \n",
            "n/private/tmp/trading-system-main-runtime\n",
            "f11\n",
            "au\n",
            "n/repository/logs/runtime.jsonl\n",
        );

        let writers = parse_writer_processes(lsof, 9999, std::path::Path::new("/repository"));

        assert_eq!(writers.len(), 1);
        assert_eq!(writers[0].pid, 4242);
        assert_eq!(
            writers[0].cwd.as_deref(),
            Some(std::path::Path::new(
                "/private/tmp/trading-system-main-runtime"
            ))
        );
    }

    #[test]
    fn unrelated_runtime_outside_repository_does_not_block_archive() {
        let lsof = concat!(
            "p4242\n",
            "ctrading_system\n",
            "fcwd\n",
            "a \n",
            "n/private/tmp/other-runtime\n",
            "f11\n",
            "au\n",
            "n/private/tmp/other-runtime/runtime.jsonl\n",
        );

        let writers = parse_writer_processes(lsof, 9999, std::path::Path::new("/repository"));

        assert!(writers.is_empty());
    }
}
