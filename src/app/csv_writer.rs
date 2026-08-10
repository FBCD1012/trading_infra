use std::{
    fs::{self, OpenOptions},
    io::{BufRead, BufReader, Write},
    path::{Path, PathBuf},
};

use crate::storage::csv::escape_field;
use anyhow::Context;
use chrono::Utc;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum CsvHeaderPolicy {
    WriteIfMissing,
    RotateDotLegacyOnMismatch,
    RotateTimestampedLegacyExtensionOnMismatch,
}

pub(crate) fn append_csv_row(
    path: impl AsRef<Path>,
    header: &str,
    fields: &[String],
    policy: CsvHeaderPolicy,
) -> anyhow::Result<()> {
    let path = path.as_ref();
    crate::storage::with_managed_path_lock(path, || {
        append_csv_row_unlocked(path, header, fields, policy)
    })
}

pub(crate) fn prepare_csv_header(
    path: impl AsRef<Path>,
    header: &str,
    policy: CsvHeaderPolicy,
) -> anyhow::Result<()> {
    let path = path.as_ref();
    crate::storage::with_managed_path_lock(path, || ensure_csv_header_policy(path, header, policy))
}

pub(crate) fn initialize_csv(
    path: impl AsRef<Path>,
    header: &str,
    policy: CsvHeaderPolicy,
) -> anyhow::Result<()> {
    let path = path.as_ref();
    crate::storage::with_managed_path_lock(path, || {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)
                .with_context(|| format!("failed to create {}", parent.display()))?;
        }
        ensure_csv_header_policy(path, header, policy)?;
        let needs_header = path.metadata().map(|meta| meta.len() == 0).unwrap_or(true);
        if needs_header {
            let mut file = OpenOptions::new().create(true).append(true).open(path)?;
            writeln!(file, "{header}")?;
        }
        Ok(())
    })
}

fn append_csv_row_unlocked(
    path: &Path,
    header: &str,
    fields: &[String],
    policy: CsvHeaderPolicy,
) -> anyhow::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .with_context(|| format!("failed to create {}", parent.display()))?;
    }
    ensure_csv_header_policy(path, header, policy)?;
    let needs_header = path.metadata().map(|meta| meta.len() == 0).unwrap_or(true);
    let mut file = OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
        .with_context(|| format!("failed to open {}", path.display()))?;
    if needs_header {
        writeln!(file, "{header}")?;
    }
    writeln!(
        file,
        "{}",
        fields
            .iter()
            .map(|field| escape_field(field))
            .collect::<Vec<_>>()
            .join(",")
    )?;
    Ok(())
}

pub(crate) fn append_csv_rows(
    path: impl AsRef<Path>,
    header: &str,
    rows: &[Vec<String>],
    policy: CsvHeaderPolicy,
) -> anyhow::Result<()> {
    if rows.is_empty() {
        return Ok(());
    }
    let path = path.as_ref();
    crate::storage::with_managed_path_lock(path, || {
        append_csv_rows_unlocked(path, header, rows, policy)
    })
}

fn append_csv_rows_unlocked(
    path: &Path,
    header: &str,
    rows: &[Vec<String>],
    policy: CsvHeaderPolicy,
) -> anyhow::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .with_context(|| format!("failed to create {}", parent.display()))?;
    }
    ensure_csv_header_policy(path, header, policy)?;
    let needs_header = path.metadata().map(|meta| meta.len() == 0).unwrap_or(true);
    let mut file = OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
        .with_context(|| format!("failed to open {}", path.display()))?;
    if needs_header {
        writeln!(file, "{header}")?;
    }
    for fields in rows {
        writeln!(
            file,
            "{}",
            fields
                .iter()
                .map(|field| escape_field(field))
                .collect::<Vec<_>>()
                .join(",")
        )?;
    }
    Ok(())
}

fn ensure_csv_header_policy(
    path: &Path,
    expected_header: &str,
    policy: CsvHeaderPolicy,
) -> anyhow::Result<()> {
    if policy == CsvHeaderPolicy::WriteIfMissing {
        return Ok(());
    }
    let Ok(meta) = path.metadata() else {
        return Ok(());
    };
    if meta.len() == 0 {
        return Ok(());
    }
    let file =
        fs::File::open(path).with_context(|| format!("failed to open {}", path.display()))?;
    let mut reader = BufReader::new(file);
    let mut first_line = String::new();
    reader
        .read_line(&mut first_line)
        .with_context(|| format!("failed to read header {}", path.display()))?;
    if first_line.trim_end_matches(['\r', '\n']) == expected_header {
        return Ok(());
    }
    let legacy = next_legacy_path(path, policy);
    fs::rename(path, &legacy).with_context(|| {
        format!(
            "failed to archive legacy csv {} -> {}",
            path.display(),
            legacy.display()
        )
    })?;
    Ok(())
}

fn next_legacy_path(path: &Path, policy: CsvHeaderPolicy) -> PathBuf {
    let base = match policy {
        CsvHeaderPolicy::WriteIfMissing => path.to_path_buf(),
        CsvHeaderPolicy::RotateDotLegacyOnMismatch => {
            PathBuf::from(format!("{}.legacy", path.display()))
        }
        CsvHeaderPolicy::RotateTimestampedLegacyExtensionOnMismatch => {
            path.with_extension(format!("legacy.{}.csv", Utc::now().format("%Y%m%d%H%M%S")))
        }
    };
    if !base.exists() {
        return base;
    }
    PathBuf::from(format!(
        "{}.{}",
        base.display(),
        Utc::now().timestamp_millis()
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_csv_path(name: &str) -> PathBuf {
        std::env::temp_dir().join(format!(
            "trading-system-{name}-{}-{}.csv",
            std::process::id(),
            Utc::now().timestamp_nanos_opt().unwrap_or_default()
        ))
    }

    #[test]
    fn append_csv_row_writes_header_and_escapes_fields() {
        let path = temp_csv_path("csv-writer-escape");
        let _ = fs::remove_file(&path);

        append_csv_row(
            &path,
            "plain,quoted,multiline",
            &[
                "alpha".to_string(),
                "a,b \"quote\"".to_string(),
                "line1\nline2".to_string(),
            ],
            CsvHeaderPolicy::WriteIfMissing,
        )
        .expect("append csv row");

        let contents = fs::read_to_string(&path).expect("read csv");
        let _ = fs::remove_file(path);

        assert!(contents.starts_with("plain,quoted,multiline\n"));
        assert!(contents.contains("alpha,\"a,b \"\"quote\"\"\",\"line1\nline2\""));
    }

    #[test]
    fn prepare_csv_header_rotates_incompatible_data_before_first_append() {
        let path = temp_csv_path("prepare-header");
        fs::write(&path, "legacy\nrow\n").expect("legacy fixture");

        prepare_csv_header(
            &path,
            "new_header",
            CsvHeaderPolicy::RotateTimestampedLegacyExtensionOnMismatch,
        )
        .expect("prepare header");

        assert!(!path.exists());
        assert!(
            fs::read_dir(path.parent().unwrap())
                .unwrap()
                .filter_map(Result::ok)
                .any(|entry| entry
                    .file_name()
                    .to_string_lossy()
                    .starts_with(path.file_stem().unwrap().to_string_lossy().as_ref()))
        );
    }

    #[test]
    fn append_csv_row_rotates_dot_legacy_on_header_mismatch() {
        let path = temp_csv_path("csv-writer-legacy");
        let legacy_path = PathBuf::from(format!("{}.legacy", path.display()));
        let _ = fs::remove_file(&path);
        let _ = fs::remove_file(&legacy_path);
        fs::write(&path, "old\nvalue\n").expect("write old csv");

        append_csv_row(
            &path,
            "new",
            &["fresh".to_string()],
            CsvHeaderPolicy::RotateDotLegacyOnMismatch,
        )
        .expect("append csv row");

        let contents = fs::read_to_string(&path).expect("read new csv");
        let legacy = fs::read_to_string(&legacy_path).expect("read legacy csv");
        let _ = fs::remove_file(path);
        let _ = fs::remove_file(legacy_path);

        assert_eq!(contents, "new\nfresh\n");
        assert_eq!(legacy, "old\nvalue\n");
    }

    #[test]
    fn append_csv_rows_writes_one_header_and_all_rows() {
        let path = temp_csv_path("csv-writer-batch");
        let _ = fs::remove_file(&path);

        super::append_csv_rows(
            &path,
            "name,value",
            &[
                vec!["first".into(), "1".into()],
                vec!["second".into(), "2".into()],
            ],
            CsvHeaderPolicy::RotateDotLegacyOnMismatch,
        )
        .expect("append csv rows");

        let contents = fs::read_to_string(&path).expect("read csv");
        let _ = fs::remove_file(path);
        assert_eq!(contents, "name,value\nfirst,1\nsecond,2\n");
    }

    #[test]
    fn managed_path_lock_blocks_csv_append() {
        let path = temp_csv_path("csv-writer-path-lock");
        let _ = fs::remove_file(&path);
        let holder_path = path.clone();
        let append_path = path.clone();
        let (locked_tx, locked_rx) = std::sync::mpsc::channel();
        let (release_tx, release_rx) = std::sync::mpsc::channel();
        let (append_done_tx, append_done_rx) = std::sync::mpsc::channel();

        let holder = std::thread::spawn(move || {
            crate::storage::with_managed_path_lock(&holder_path, || {
                locked_tx.send(()).expect("signal held path lock");
                release_rx.recv().expect("release held path lock");
                Ok(())
            })
            .expect("hold managed path lock");
        });
        locked_rx.recv().expect("path lock acquired");

        let appender = std::thread::spawn(move || {
            append_csv_row(
                &append_path,
                "name",
                &["locked-row".to_string()],
                CsvHeaderPolicy::WriteIfMissing,
            )
            .expect("append after path lock release");
            append_done_tx.send(()).expect("signal append complete");
        });

        assert!(
            append_done_rx
                .recv_timeout(std::time::Duration::from_millis(100))
                .is_err(),
            "append must wait while the managed path lock is held"
        );
        release_tx.send(()).expect("release path lock");
        append_done_rx
            .recv_timeout(std::time::Duration::from_secs(2))
            .expect("append completes after release");
        holder.join().expect("join lock holder");
        appender.join().expect("join appender");

        assert_eq!(
            fs::read_to_string(&path).expect("read csv"),
            "name\nlocked-row\n"
        );
        let _ = fs::remove_file(path);
    }

    #[test]
    fn managed_rotation_keeps_old_and_new_rows_in_separate_files() {
        let path = temp_csv_path("csv-writer-rotation-integrity");
        let archive = PathBuf::from(format!("{}.1.gz", path.display()));
        let _ = fs::remove_file(&path);
        let _ = fs::remove_file(&archive);
        append_csv_row(
            &path,
            "name",
            &["old-row".to_string()],
            CsvHeaderPolicy::WriteIfMissing,
        )
        .expect("append old row");

        crate::storage::rotate_compressed_if_needed(
            &path,
            crate::storage::StorageRetention {
                max_file_bytes: 1,
                max_archives: 2,
            },
        )
        .expect("rotate old active csv");
        append_csv_row(
            &path,
            "name",
            &["new-row".to_string()],
            CsvHeaderPolicy::WriteIfMissing,
        )
        .expect("append new row");

        let archived = std::process::Command::new("gzip")
            .args(["-dc"])
            .arg(&archive)
            .output()
            .expect("read compressed archive");
        assert!(archived.status.success());
        assert_eq!(String::from_utf8_lossy(&archived.stdout), "name\nold-row\n");
        assert_eq!(
            fs::read_to_string(&path).expect("read new active csv"),
            "name\nnew-row\n"
        );

        let _ = fs::remove_file(path);
        let _ = fs::remove_file(archive);
    }
}
