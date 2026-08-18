use std::path::Path;

use serde::Serialize;

use super::atomic_file::{self, Durability, WritePolicy};

pub fn write_compact<T: Serialize + ?Sized>(path: &Path, value: &T) -> anyhow::Result<()> {
    atomic_file::write_bytes(
        path,
        &serde_json::to_vec(value)?,
        WritePolicy::Replace,
        Durability::Buffered,
    )
}

pub fn write_pretty<T: Serialize + ?Sized>(path: &Path, value: &T) -> anyhow::Result<()> {
    atomic_file::write_bytes(
        path,
        &serde_json::to_vec_pretty(value)?,
        WritePolicy::Replace,
        Durability::Buffered,
    )
}

pub fn write_pretty_durable<T: Serialize + ?Sized>(path: &Path, value: &T) -> anyhow::Result<()> {
    let mut bytes = serde_json::to_vec_pretty(value)?;
    bytes.push(b'\n');
    atomic_file::write_bytes(path, &bytes, WritePolicy::Replace, Durability::FileSync)
}

pub fn write_pretty_fully_durable<T: Serialize + ?Sized>(
    path: &Path,
    value: &T,
) -> anyhow::Result<()> {
    let mut bytes = serde_json::to_vec_pretty(value)?;
    bytes.push(b'\n');
    atomic_file::write_bytes(
        path,
        &bytes,
        WritePolicy::Replace,
        Durability::FileAndParentSync,
    )
}

#[cfg(test)]
mod tests {
    use serde::Serialize;

    #[derive(Serialize)]
    struct Sample {
        name: &'static str,
        value: u64,
    }

    fn temp_path(name: &str) -> std::path::PathBuf {
        let unique = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        std::env::temp_dir()
            .join(format!(
                "trading-system-atomic-json-{}-{unique}",
                std::process::id()
            ))
            .join(name)
    }

    #[test]
    fn compact_write_creates_parent_and_replaces_existing_value() {
        let path = temp_path("compact/state.json");
        super::write_compact(
            &path,
            &Sample {
                name: "old",
                value: 1,
            },
        )
        .expect("write old");
        super::write_compact(
            &path,
            &Sample {
                name: "new",
                value: 2,
            },
        )
        .expect("replace");
        assert_eq!(
            std::fs::read_to_string(&path).expect("read compact json"),
            r#"{"name":"new","value":2}"#
        );
        std::fs::remove_dir_all(path.ancestors().nth(1).expect("test root")).ok();
    }

    #[test]
    fn pretty_durable_write_preserves_trailing_newline() {
        let path = temp_path("pretty/state.json");
        super::write_pretty_durable(
            &path,
            &Sample {
                name: "alpha",
                value: 3,
            },
        )
        .expect("write pretty json");
        let contents = std::fs::read_to_string(&path).expect("read pretty json");
        assert!(contents.contains("\n  \"name\": \"alpha\","));
        assert!(contents.ends_with("}\n"));
        std::fs::remove_dir_all(path.ancestors().nth(1).expect("test root")).ok();
    }

    #[test]
    fn pretty_write_has_no_trailing_newline() {
        let path = temp_path("pretty-buffered/state.json");
        super::write_pretty(
            &path,
            &Sample {
                name: "alpha",
                value: 3,
            },
        )
        .expect("write pretty json");
        assert_eq!(
            std::fs::read_to_string(&path).expect("read pretty json"),
            "{\n  \"name\": \"alpha\",\n  \"value\": 3\n}"
        );
        std::fs::remove_dir_all(path.ancestors().nth(1).expect("test root")).ok();
    }

    #[test]
    fn fully_durable_pretty_write_preserves_archive_wire_bytes() {
        let path = temp_path("pretty-parent-durable/manifest.json");
        super::write_pretty_fully_durable(
            &path,
            &Sample {
                name: "archive",
                value: 4,
            },
        )
        .expect("write fully durable pretty json");
        assert_eq!(
            std::fs::read_to_string(&path).expect("read pretty json"),
            "{\n  \"name\": \"archive\",\n  \"value\": 4\n}\n"
        );
        std::fs::remove_dir_all(path.ancestors().nth(1).expect("test root")).ok();
    }
}
