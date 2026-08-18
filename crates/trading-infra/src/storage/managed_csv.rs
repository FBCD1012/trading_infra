use std::{
    collections::HashMap,
    fs::{self, OpenOptions},
    io::{BufRead, BufReader, Write},
    path::{Component, Path, PathBuf},
    sync::{Arc, Mutex, OnceLock, Weak},
};

use anyhow::{Context, ensure};

static PATH_LOCKS: OnceLock<Mutex<HashMap<PathBuf, Weak<Mutex<()>>>>> = OnceLock::new();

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
    if let Some(parent) = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
    {
        fs::create_dir_all(parent)
            .with_context(|| format!("failed to create {}", parent.display()))?;
    }
    let mut file = OpenOptions::new().create_new(true).write(true).open(path)?;
    writeln!(file, "{header}")?;
    file.sync_all()?;
    Ok(())
}

fn with_path_lock<T>(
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
    use super::{ensure_exact_header, initialize_new};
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
}
