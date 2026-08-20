use std::{
    fs::File,
    io::{BufRead, BufReader},
    path::Path,
};

use anyhow::Context;
use serde::{Serialize, de::DeserializeOwned};

use super::managed_csv::{AppendDurability, append_preformatted_rows};

pub fn append<T: Serialize + ?Sized>(path: impl AsRef<Path>, value: &T) -> anyhow::Result<()> {
    append_with_durability(path, value, AppendDurability::Buffered)
}

pub fn append_durable<T: Serialize + ?Sized>(
    path: impl AsRef<Path>,
    value: &T,
) -> anyhow::Result<()> {
    append_with_durability(path, value, AppendDurability::FileSync)
}

fn append_with_durability<T: Serialize + ?Sized>(
    path: impl AsRef<Path>,
    value: &T,
    durability: AppendDurability,
) -> anyhow::Result<()> {
    let row = serde_json::to_string(value).context("failed to serialize jsonl entry")?;
    append_preformatted_rows(path, &[row], durability)
}

pub fn read_all<T: DeserializeOwned>(path: impl AsRef<Path>) -> anyhow::Result<Vec<T>> {
    let path = path.as_ref();
    let file =
        File::open(path).with_context(|| format!("failed to read JSONL {}", path.display()))?;
    let mut values = Vec::new();
    for line in BufReader::new(file).lines() {
        let line = line.with_context(|| format!("failed to read JSONL {}", path.display()))?;
        if line.trim().is_empty() {
            continue;
        }
        for value in serde_json::Deserializer::from_str(&line).into_iter::<T>() {
            values.push(value.with_context(|| format!("failed to parse JSONL entry: {line}"))?);
        }
    }
    Ok(values)
}

pub fn encode_all<T: Serialize>(values: &[T]) -> anyhow::Result<String> {
    let mut output = String::new();
    for value in values {
        output.push_str(&serde_json::to_string(value).context("failed to serialize jsonl entry")?);
        output.push('\n');
    }
    Ok(output)
}

#[cfg(test)]
mod tests {
    use serde::{Deserialize, Serialize};

    #[derive(Debug, Deserialize, PartialEq, Serialize)]
    struct Sample {
        name: String,
        value: u64,
    }

    fn temp_path(name: &str) -> std::path::PathBuf {
        let unique = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        std::env::temp_dir()
            .join(format!(
                "trading-system-jsonl-{}-{unique}",
                std::process::id()
            ))
            .join(name)
    }

    #[test]
    fn append_creates_parent_and_preserves_compact_wire_format() {
        let path = temp_path("nested/events.jsonl");
        super::append(
            &path,
            &Sample {
                name: "first".to_owned(),
                value: 1,
            },
        )
        .expect("append first event");
        super::append(
            &path,
            &Sample {
                name: "second".to_owned(),
                value: 2,
            },
        )
        .expect("append second event");

        assert_eq!(
            std::fs::read_to_string(&path).expect("read JSONL"),
            "{\"name\":\"first\",\"value\":1}\n{\"name\":\"second\",\"value\":2}\n"
        );
        std::fs::remove_dir_all(path.ancestors().nth(1).expect("test root")).ok();
    }

    #[test]
    fn read_all_ignores_blank_lines_and_reports_the_invalid_line() {
        let path = temp_path("events.jsonl");
        std::fs::create_dir_all(path.parent().expect("parent")).expect("create parent");
        std::fs::write(&path, "\n{\"name\":\"ok\",\"value\":3}\nnot-json\n")
            .expect("write fixture");

        let error = super::read_all::<Sample>(&path).expect_err("invalid JSONL must fail");
        assert!(error.to_string().contains("not-json"));
        std::fs::remove_dir_all(path.parent().expect("test root")).ok();
    }

    #[test]
    fn encode_all_matches_append_wire_format() {
        let encoded = super::encode_all(&[
            Sample {
                name: "alpha".to_owned(),
                value: 4,
            },
            Sample {
                name: "beta".to_owned(),
                value: 5,
            },
        ])
        .expect("encode JSONL");

        assert_eq!(
            encoded,
            "{\"name\":\"alpha\",\"value\":4}\n{\"name\":\"beta\",\"value\":5}\n"
        );
    }

    #[test]
    fn durable_append_uses_the_shared_path_lock() {
        let path = temp_path("locked/events.jsonl");
        let holder_path = path.clone();
        let writer_path = path.clone();
        let (locked_tx, locked_rx) = std::sync::mpsc::channel();
        let (release_tx, release_rx) = std::sync::mpsc::channel();
        let (done_tx, done_rx) = std::sync::mpsc::channel();
        let holder = std::thread::spawn(move || {
            crate::storage::managed_csv::with_path_lock(&holder_path, || {
                locked_tx.send(()).expect("signal held JSONL path lock");
                release_rx.recv().expect("release JSONL path lock");
                Ok(())
            })
            .expect("hold JSONL path lock");
        });
        locked_rx.recv().expect("JSONL path lock acquired");

        let writer = std::thread::spawn(move || {
            super::append_durable(
                &writer_path,
                &Sample {
                    name: "locked".to_owned(),
                    value: 6,
                },
            )
            .expect("append durable JSONL");
            done_tx.send(()).expect("signal JSONL append done");
        });
        assert!(
            done_rx
                .recv_timeout(std::time::Duration::from_millis(100))
                .is_err(),
            "JSONL append must wait while another writer owns the path lock"
        );
        release_tx.send(()).expect("release JSONL path lock");
        done_rx
            .recv_timeout(std::time::Duration::from_secs(2))
            .expect("JSONL append completes after release");
        holder.join().expect("join lock holder");
        writer.join().expect("join JSONL writer");
        assert_eq!(
            std::fs::read_to_string(&path).expect("read JSONL"),
            "{\"name\":\"locked\",\"value\":6}\n"
        );
        std::fs::remove_dir_all(path.ancestors().nth(1).expect("test root")).ok();
    }
}
