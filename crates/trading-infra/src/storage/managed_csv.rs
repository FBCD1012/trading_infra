use std::{
    collections::{HashMap, HashSet},
    fs::{self, OpenOptions},
    io::{BufRead, BufReader, Write},
    path::{Component, Path, PathBuf},
    sync::{Arc, Mutex, OnceLock, Weak},
};

use anyhow::{Context, ensure};
use chrono::Utc;

use super::csv::escape_field;

static PATH_LOCKS: OnceLock<Mutex<HashMap<PathBuf, Weak<Mutex<()>>>>> = OnceLock::new();

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum CsvHeaderPolicy {
    WriteIfMissing,
    RotateDotLegacyOnMismatch,
    RotateTimestampedLegacyExtensionOnMismatch,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AppendDurability {
    Buffered,
    FileSync,
}

#[derive(Debug)]
pub struct IdempotentCsvLedger {
    path: PathBuf,
    header: String,
    policy: CsvHeaderPolicy,
    identities: HashSet<String>,
}

impl IdempotentCsvLedger {
    pub fn open(
        path: impl AsRef<Path>,
        header: impl Into<String>,
        policy: CsvHeaderPolicy,
        identity_column: &str,
    ) -> anyhow::Result<Self> {
        let path = path.as_ref().to_path_buf();
        let header = header.into();
        initialize_csv(&path, &header, policy)?;
        let identities = load_unique_column(&path, identity_column)?;
        Ok(Self {
            path,
            header,
            policy,
            identities,
        })
    }

    pub fn contains(&self, identity: &str) -> bool {
        self.identities.contains(identity)
    }

    pub fn append_if_new(&mut self, identity: &str, fields: &[String]) -> anyhow::Result<bool> {
        if self.contains(identity) {
            return Ok(false);
        }
        append_csv_row(&self.path, &self.header, fields, self.policy)?;
        self.identities.insert(identity.to_owned());
        Ok(true)
    }
}

pub fn append_preformatted_rows(
    path: impl AsRef<Path>,
    rows: &[String],
    durability: AppendDurability,
) -> anyhow::Result<()> {
    if rows.is_empty() {
        return Ok(());
    }
    let path = path.as_ref();
    with_path_lock(path, || {
        create_parent(path)?;
        let mut file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(path)
            .with_context(|| format!("failed to open {}", path.display()))?;
        for row in rows {
            file.write_all(row.as_bytes())?;
            file.write_all(b"\n")?;
        }
        if durability == AppendDurability::FileSync {
            file.sync_all()?;
        }
        Ok(())
    })
}

pub fn append_csv_row(
    path: impl AsRef<Path>,
    header: &str,
    fields: &[String],
    policy: CsvHeaderPolicy,
) -> anyhow::Result<()> {
    validate_csv_row_width(header, fields)?;
    let path = path.as_ref();
    with_path_lock(path, || {
        append_csv_fields_unlocked(path, header, std::iter::once(fields), policy)
    })
}

pub fn append_csv_rows(
    path: impl AsRef<Path>,
    header: &str,
    rows: &[Vec<String>],
    policy: CsvHeaderPolicy,
) -> anyhow::Result<()> {
    if rows.is_empty() {
        return Ok(());
    }
    for fields in rows {
        validate_csv_row_width(header, fields)?;
    }
    let path = path.as_ref();
    with_path_lock(path, || {
        append_csv_fields_unlocked(path, header, rows.iter().map(Vec::as_slice), policy)
    })
}

fn validate_csv_row_width(header: &str, fields: &[String]) -> anyhow::Result<()> {
    let expected = super::csv::parse_line(header).len();
    ensure!(
        fields.len() == expected,
        "CSV row width mismatch: expected {expected}, got {}",
        fields.len()
    );
    Ok(())
}

pub fn prepare_csv_header(
    path: impl AsRef<Path>,
    header: &str,
    policy: CsvHeaderPolicy,
) -> anyhow::Result<()> {
    let path = path.as_ref();
    with_path_lock(path, || ensure_csv_header_policy(path, header, policy))
}

pub fn initialize_csv(
    path: impl AsRef<Path>,
    header: &str,
    policy: CsvHeaderPolicy,
) -> anyhow::Result<()> {
    let path = path.as_ref();
    with_path_lock(path, || {
        create_parent(path)?;
        ensure_csv_header_policy(path, header, policy)?;
        let needs_header = path.metadata().map(|meta| meta.len() == 0).unwrap_or(true);
        if needs_header {
            let mut file = OpenOptions::new().create(true).append(true).open(path)?;
            writeln!(file, "{header}")?;
        }
        Ok(())
    })
}

pub fn load_unique_column(path: &Path, column: &str) -> anyhow::Result<HashSet<String>> {
    let Ok(file) = fs::File::open(path) else {
        return Ok(HashSet::new());
    };
    let mut lines = BufReader::new(file).lines();
    let Some(header) = lines.next().transpose()? else {
        return Ok(HashSet::new());
    };
    let headers = super::csv::parse_line(&header);
    let Some(index) = headers.iter().position(|field| field == column) else {
        return Ok(HashSet::new());
    };
    let mut values = HashSet::new();
    for line in lines {
        let fields = super::csv::parse_line(&line?);
        if let Some(value) = fields.get(index).filter(|value| !value.is_empty()) {
            values.insert(value.clone());
        }
    }
    Ok(values)
}

fn append_csv_fields_unlocked<'a>(
    path: &Path,
    header: &str,
    rows: impl IntoIterator<Item = &'a [String]>,
    policy: CsvHeaderPolicy,
) -> anyhow::Result<()> {
    create_parent(path)?;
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

pub fn initialize_new(path: &Path, header: &str) -> anyhow::Result<()> {
    with_path_lock(path, || initialize_new_unlocked(path, header))
}

pub fn ensure_exact_header(path: &Path, header: &str) -> anyhow::Result<()> {
    with_path_lock(path, || match initialize_new_unlocked(path, header) {
        Ok(()) => Ok(()),
        Err(error)
            if error
                .downcast_ref::<std::io::Error>()
                .is_some_and(|error| error.kind() == std::io::ErrorKind::AlreadyExists) =>
        {
            let existing = BufReader::new(
                fs::File::open(path)
                    .with_context(|| format!("failed to open CSV {}", path.display()))?,
            )
            .lines()
            .next()
            .transpose()?
            .unwrap_or_default();
            ensure!(
                existing == header,
                "CSV header mismatch for {}",
                path.display()
            );
            Ok(())
        }
        Err(error) => Err(error),
    })
}

fn initialize_new_unlocked(path: &Path, header: &str) -> anyhow::Result<()> {
    create_parent(path)?;
    let mut file = OpenOptions::new().create_new(true).write(true).open(path)?;
    writeln!(file, "{header}")?;
    file.sync_all()?;
    Ok(())
}

pub fn with_path_lock<T>(
    path: &Path,
    operation: impl FnOnce() -> anyhow::Result<T>,
) -> anyhow::Result<T> {
    let key = normalized_path(path)?;
    let registry = PATH_LOCKS.get_or_init(|| Mutex::new(HashMap::new()));
    let lock = {
        let mut locks = registry
            .lock()
            .map_err(|_| anyhow::anyhow!("managed CSV lock registry is poisoned"))?;
        if let Some(existing) = locks.get(&key).and_then(Weak::upgrade) {
            existing
        } else {
            locks.retain(|_, lock| lock.strong_count() > 0);
            let created = Arc::new(Mutex::new(()));
            locks.insert(key.clone(), Arc::downgrade(&created));
            created
        }
    };
    let _guard = lock
        .lock()
        .map_err(|_| anyhow::anyhow!("managed CSV lock is poisoned for {}", key.display()))?;
    operation()
}

fn create_parent(path: &Path) -> anyhow::Result<()> {
    if let Some(parent) = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
    {
        fs::create_dir_all(parent)
            .with_context(|| format!("failed to create {}", parent.display()))?;
    }
    Ok(())
}

fn normalized_path(path: &Path) -> anyhow::Result<PathBuf> {
    let absolute = if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir()
            .context("failed to resolve current directory for managed CSV")?
            .join(path)
    };
    let mut normalized = PathBuf::new();
    for component in absolute.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                normalized.pop();
            }
            Component::Prefix(_) | Component::RootDir | Component::Normal(_) => {
                normalized.push(component.as_os_str());
            }
        }
    }
    Ok(normalized)
}

#[cfg(test)]
mod tests {
    use super::{
        AppendDurability, CsvHeaderPolicy, IdempotentCsvLedger, append_csv_row, append_csv_rows,
        append_preformatted_rows, ensure_exact_header, initialize_new, load_unique_column,
        prepare_csv_header, with_path_lock,
    };
    use std::{fs, path::PathBuf};

    fn temp_root(name: &str) -> PathBuf {
        let unique = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        std::env::temp_dir().join(format!(
            "trading-infra-managed-csv-{name}-{}-{unique}",
            std::process::id()
        ))
    }

    #[test]
    fn initialize_new_creates_one_exact_durable_header() {
        let root = temp_root("initialize");
        let path = root.join("nested/events.csv");

        initialize_new(&path, "event_id,value").unwrap();

        assert_eq!(fs::read_to_string(&path).unwrap(), "event_id,value\n");
        assert!(initialize_new(&path, "event_id,value").is_err());
        assert_eq!(fs::read_to_string(&path).unwrap(), "event_id,value\n");
        fs::remove_dir_all(root).ok();
    }

    #[test]
    fn ensure_exact_header_creates_missing_and_rejects_mismatch() {
        let root = temp_root("ensure");
        let path = root.join("events.csv");

        ensure_exact_header(&path, "event_id,value").unwrap();
        ensure_exact_header(&path, "event_id,value").unwrap();
        let error = ensure_exact_header(&path, "different").unwrap_err();

        assert!(error.to_string().contains("CSV header mismatch"));
        assert_eq!(fs::read_to_string(&path).unwrap(), "event_id,value\n");
        fs::remove_dir_all(root).ok();
    }

    #[test]
    fn append_row_writes_header_and_escapes_fields() {
        let root = temp_root("append-escape");
        let path = root.join("events.csv");

        append_csv_row(
            &path,
            "plain,quoted,multiline",
            &[
                "alpha".into(),
                "a,b \"quote\"".into(),
                "line1\nline2".into(),
            ],
            CsvHeaderPolicy::WriteIfMissing,
        )
        .unwrap();

        let contents = fs::read_to_string(&path).unwrap();
        assert!(contents.starts_with("plain,quoted,multiline\n"));
        assert!(contents.contains("alpha,\"a,b \"\"quote\"\"\",\"line1\nline2\""));
        fs::remove_dir_all(root).ok();
    }

    #[test]
    fn append_rejects_row_width_mismatch_before_creating_or_rotating_files() {
        let root = temp_root("width-mismatch");
        let path = root.join("events.csv");

        let error = append_csv_row(
            &path,
            "event_id,value",
            &["event-1".into()],
            CsvHeaderPolicy::RotateTimestampedLegacyExtensionOnMismatch,
        )
        .expect_err("short row must fail closed");

        assert!(error.to_string().contains("CSV row width mismatch"));
        assert!(!path.exists());
        fs::remove_dir_all(root).ok();
    }

    #[test]
    fn load_unique_column_restores_non_empty_values_by_header_name() {
        let root = temp_root("load-unique-column");
        let path = root.join("events.csv");
        fs::create_dir_all(&root).unwrap();
        fs::write(
            &path,
            "event_id,label,detail\nevent-1,alpha,plain\nevent-2,\"beta,quoted\",x\nevent-1,duplicate,y\n,missing,z\n",
        )
        .unwrap();

        assert_eq!(
            load_unique_column(&path, "event_id").unwrap(),
            std::collections::HashSet::from(["event-1".to_string(), "event-2".to_string()])
        );
        assert!(load_unique_column(&path, "absent").unwrap().is_empty());
        assert!(
            load_unique_column(&root.join("missing.csv"), "event_id")
                .unwrap()
                .is_empty()
        );
        fs::remove_dir_all(root).ok();
    }

    #[test]
    fn idempotent_ledger_restores_identity_and_records_only_once() {
        let root = temp_root("idempotent-ledger");
        let path = root.join("events.csv");
        let header = "event_id,value";
        let policy = CsvHeaderPolicy::RotateTimestampedLegacyExtensionOnMismatch;

        let mut ledger = IdempotentCsvLedger::open(&path, header, policy, "event_id").unwrap();
        assert!(
            ledger
                .append_if_new("event,one", &["event,one".to_owned(), "first".to_owned()])
                .unwrap()
        );
        assert!(!ledger.append_if_new("event,one", &[]).unwrap());
        drop(ledger);

        let mut reopened = IdempotentCsvLedger::open(&path, header, policy, "event_id").unwrap();
        assert!(reopened.contains("event,one"));
        assert!(!reopened.append_if_new("event,one", &[]).unwrap());
        assert!(
            reopened
                .append_if_new("event-two", &["event-two".to_owned(), "second".to_owned()])
                .unwrap()
        );

        let contents = fs::read_to_string(&path).unwrap();
        assert_eq!(contents.lines().count(), 3);
        assert!(contents.contains("\"event,one\",first"));
        fs::remove_dir_all(root).ok();
    }

    #[test]
    fn explicit_rotation_policies_preserve_legacy_bytes() {
        let root = temp_root("rotation-policies");
        fs::create_dir_all(&root).unwrap();
        let dot_path = root.join("dot.csv");
        let dot_legacy = PathBuf::from(format!("{}.legacy", dot_path.display()));
        fs::write(&dot_path, "old\nvalue\n").unwrap();
        append_csv_row(
            &dot_path,
            "new",
            &["fresh".into()],
            CsvHeaderPolicy::RotateDotLegacyOnMismatch,
        )
        .unwrap();
        assert_eq!(fs::read_to_string(&dot_legacy).unwrap(), "old\nvalue\n");
        assert_eq!(fs::read_to_string(&dot_path).unwrap(), "new\nfresh\n");

        let timestamped_path = root.join("timestamped.csv");
        fs::write(&timestamped_path, "legacy\nrow\n").unwrap();
        prepare_csv_header(
            &timestamped_path,
            "new_header",
            CsvHeaderPolicy::RotateTimestampedLegacyExtensionOnMismatch,
        )
        .unwrap();
        assert!(!timestamped_path.exists());
        assert!(
            fs::read_dir(&root)
                .unwrap()
                .filter_map(Result::ok)
                .any(|entry| {
                    entry
                        .file_name()
                        .to_string_lossy()
                        .starts_with("timestamped.legacy.")
                })
        );
        fs::remove_dir_all(root).ok();
    }

    #[test]
    fn batch_append_writes_one_header_and_preserves_row_order() {
        let root = temp_root("batch");
        let path = root.join("events.csv");

        append_csv_rows(
            &path,
            "name,value",
            &[
                vec!["first".into(), "1".into()],
                vec!["second".into(), "2".into()],
            ],
            CsvHeaderPolicy::RotateDotLegacyOnMismatch,
        )
        .unwrap();

        assert_eq!(
            fs::read_to_string(&path).unwrap(),
            "name,value\nfirst,1\nsecond,2\n"
        );
        fs::remove_dir_all(root).ok();
    }

    #[test]
    fn path_lock_blocks_append_until_the_active_writer_releases() {
        let root = temp_root("path-lock");
        let path = root.join("events.csv");
        let holder_path = path.clone();
        let append_path = path.clone();
        let (locked_tx, locked_rx) = std::sync::mpsc::channel();
        let (release_tx, release_rx) = std::sync::mpsc::channel();
        let (done_tx, done_rx) = std::sync::mpsc::channel();

        let holder = std::thread::spawn(move || {
            with_path_lock(&holder_path, || {
                locked_tx.send(()).unwrap();
                release_rx.recv().unwrap();
                Ok(())
            })
            .unwrap();
        });
        locked_rx.recv().unwrap();
        let appender = std::thread::spawn(move || {
            append_csv_row(
                &append_path,
                "name",
                &["locked-row".into()],
                CsvHeaderPolicy::WriteIfMissing,
            )
            .unwrap();
            done_tx.send(()).unwrap();
        });

        assert!(
            done_rx
                .recv_timeout(std::time::Duration::from_millis(100))
                .is_err()
        );
        release_tx.send(()).unwrap();
        done_rx
            .recv_timeout(std::time::Duration::from_secs(2))
            .unwrap();
        holder.join().unwrap();
        appender.join().unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), "name\nlocked-row\n");
        fs::remove_dir_all(root).ok();
    }

    #[test]
    fn raw_rows_preserve_supplied_bytes_and_add_one_newline_each() {
        let root = temp_root("raw-rows");
        let path = root.join("events.csv");

        append_preformatted_rows(
            &path,
            &["first,\"quoted,value\"".into(), "second,plain".into()],
            AppendDurability::Buffered,
        )
        .unwrap();

        assert_eq!(
            fs::read_to_string(&path).unwrap(),
            "first,\"quoted,value\"\nsecond,plain\n"
        );
        fs::remove_dir_all(root).ok();
    }

    #[test]
    fn raw_rows_empty_batch_is_a_no_op_without_creating_a_file() {
        let root = temp_root("raw-empty");
        let path = root.join("events.csv");

        append_preformatted_rows(&path, &[], AppendDurability::FileSync).unwrap();

        assert!(!path.exists());
        fs::remove_dir_all(root).ok();
    }

    #[test]
    fn raw_rows_share_the_canonical_path_lock() {
        let root = temp_root("raw-lock");
        let path = root.join("events.csv");
        let holder_path = path.clone();
        let append_path = path.clone();
        let (locked_tx, locked_rx) = std::sync::mpsc::channel();
        let (release_tx, release_rx) = std::sync::mpsc::channel();
        let (done_tx, done_rx) = std::sync::mpsc::channel();

        let holder = std::thread::spawn(move || {
            with_path_lock(&holder_path, || {
                locked_tx.send(()).unwrap();
                release_rx.recv().unwrap();
                Ok(())
            })
            .unwrap();
        });
        locked_rx.recv().unwrap();
        let appender = std::thread::spawn(move || {
            append_preformatted_rows(
                &append_path,
                &["raw,row".into()],
                AppendDurability::FileSync,
            )
            .unwrap();
            done_tx.send(()).unwrap();
        });

        assert!(
            done_rx
                .recv_timeout(std::time::Duration::from_millis(100))
                .is_err()
        );
        release_tx.send(()).unwrap();
        done_rx
            .recv_timeout(std::time::Duration::from_secs(2))
            .unwrap();
        holder.join().unwrap();
        appender.join().unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), "raw,row\n");
        fs::remove_dir_all(root).ok();
    }
}
