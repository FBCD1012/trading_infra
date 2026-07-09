use std::{
    fs::{self, OpenOptions},
    io::{BufRead, BufReader, Write},
    path::{Path, PathBuf},
};

use anyhow::Context;
use chrono::Utc;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum CsvHeaderPolicy {
    WriteIfMissing,
    RotateDotLegacyOnMismatch,
    RotateTimestampedLegacyExtensionOnMismatch,
}

pub(super) fn append_csv_row(
    path: impl AsRef<Path>,
    header: &str,
    fields: &[String],
    policy: CsvHeaderPolicy,
) -> anyhow::Result<()> {
    let path = path.as_ref();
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
            .map(|field| csv_escape(field))
            .collect::<Vec<_>>()
            .join(",")
    )?;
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

fn csv_escape(value: &str) -> String {
    if value.contains(',') || value.contains('"') || value.contains('\n') {
        format!("\"{}\"", value.replace('"', "\"\""))
    } else {
        value.to_string()
    }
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
}
