use std::{fs, path::Path};

use anyhow::Context;
use serde::{Serialize, de::DeserializeOwned};

use super::atomic_file::{self, Durability, WritePolicy};

pub fn read<T: DeserializeOwned>(path: &Path) -> anyhow::Result<T> {
    let bytes =
        fs::read(path).with_context(|| format!("failed to read JSON {}", path.display()))?;
    serde_json::from_slice(&bytes)
        .with_context(|| format!("failed to parse JSON {}", path.display()))
}

pub fn read_or_default<T: DeserializeOwned + Default>(path: &Path) -> anyhow::Result<T> {
    match read(path) {
        Ok(value) => Ok(value),
        Err(error)
            if error
                .downcast_ref::<std::io::Error>()
                .is_some_and(|source| source.kind() == std::io::ErrorKind::NotFound) =>
        {
            Ok(T::default())
        }
        Err(error) => Err(error),
    }
}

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

pub fn write_pretty_new<T: Serialize + ?Sized>(path: &Path, value: &T) -> anyhow::Result<()> {
    atomic_file::write_bytes(
        path,
        &serde_json::to_vec_pretty(value)?,
        WritePolicy::RejectExisting,
        Durability::Buffered,
    )
}

pub fn pretty_bytes<T: Serialize + ?Sized>(value: &T) -> anyhow::Result<Vec<u8>> {
    let mut bytes = serde_json::to_vec_pretty(value)?;
    bytes.push(b'\n');
    Ok(bytes)
}

pub fn write_pretty_durable<T: Serialize + ?Sized>(path: &Path, value: &T) -> anyhow::Result<()> {
    let bytes = pretty_bytes(value)?;
    atomic_file::write_bytes(path, &bytes, WritePolicy::Replace, Durability::FileSync)
}

pub fn write_pretty_durable_new<T: Serialize + ?Sized>(
    path: &Path,
    value: &T,
) -> anyhow::Result<()> {
    let bytes = pretty_bytes(value)?;
    atomic_file::write_bytes(
        path,
        &bytes,
        WritePolicy::RejectExisting,
        Durability::FileSync,
    )
}

pub fn write_pretty_fully_durable<T: Serialize + ?Sized>(
    path: &Path,
    value: &T,
) -> anyhow::Result<()> {
    let bytes = pretty_bytes(value)?;
    atomic_file::write_bytes(
        path,
        &bytes,
        WritePolicy::Replace,
        Durability::FileAndParentSync,
    )
}

#[cfg(test)]
mod tests {
    use serde::{Deserialize, Serialize};

    #[derive(Debug, Default, Deserialize, PartialEq, Serialize)]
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
                name: "old".to_owned(),
                value: 1,
            },
        )
        .expect("write old");
        super::write_compact(
            &path,
            &Sample {
                name: "new".to_owned(),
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
                name: "alpha".to_owned(),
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
                name: "alpha".to_owned(),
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
    fn pretty_new_rejects_replacement_and_preserves_original_bytes() {
        let path = temp_path("pretty-new/artifact.json");
        super::write_pretty_new(
            &path,
            &Sample {
                name: "original".to_owned(),
                value: 8,
            },
        )
        .expect("write immutable JSON");
        let original = std::fs::read(&path).expect("read original JSON");

        assert!(
            super::write_pretty_new(
                &path,
                &Sample {
                    name: "replacement".to_owned(),
                    value: 9,
                },
            )
            .is_err()
        );
        assert_eq!(std::fs::read(&path).expect("read preserved JSON"), original);
        assert!(!original.ends_with(b"\n"));
        std::fs::remove_dir_all(path.ancestors().nth(1).expect("test root")).ok();
    }

    #[test]
    fn durable_pretty_new_preserves_the_trailing_newline_contract() {
        let path = temp_path("pretty-durable-new/artifact.json");
        super::write_pretty_durable_new(
            &path,
            &Sample {
                name: "immutable".to_owned(),
                value: 10,
            },
        )
        .expect("write durable immutable JSON");

        assert!(
            std::fs::read(&path)
                .expect("read durable JSON")
                .ends_with(b"}\n")
        );
        std::fs::remove_dir_all(path.ancestors().nth(1).expect("test root")).ok();
    }

    #[test]
    fn fully_durable_pretty_write_preserves_archive_wire_bytes() {
        let path = temp_path("pretty-parent-durable/manifest.json");
        super::write_pretty_fully_durable(
            &path,
            &Sample {
                name: "archive".to_owned(),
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

    #[test]
    fn pretty_bytes_preserve_the_durable_json_wire_contract() {
        let bytes = super::pretty_bytes(&Sample {
            name: "artifact".to_owned(),
            value: 12,
        })
        .expect("encode pretty JSON");

        assert_eq!(bytes, b"{\n  \"name\": \"artifact\",\n  \"value\": 12\n}\n");
    }

    #[test]
    fn read_and_read_or_default_share_strict_json_loading() {
        let path = temp_path("read/state.json");
        super::write_compact(
            &path,
            &Sample {
                name: "loaded".to_owned(),
                value: 7,
            },
        )
        .expect("write fixture");

        let loaded: Sample = super::read(&path).expect("read JSON");
        assert_eq!(
            loaded,
            Sample {
                name: "loaded".to_owned(),
                value: 7
            }
        );
        let missing: Vec<String> =
            super::read_or_default(&path.with_file_name("missing.json")).expect("missing default");
        assert!(missing.is_empty());

        std::fs::write(&path, b"not-json").expect("write invalid fixture");
        assert!(super::read::<Sample>(&path).is_err());
        assert!(super::read_or_default::<Sample>(&path).is_err());
        std::fs::remove_dir_all(path.ancestors().nth(1).expect("test root")).ok();
    }
}
