use super::*;

pub(super) struct RuntimeLock {
    path: PathBuf,
}

impl RuntimeLock {
    pub(super) fn acquire(path: &Path) -> anyhow::Result<Self> {
        for attempt in 0..2 {
            match OpenOptions::new().create_new(true).write(true).open(path) {
                Ok(mut file) => {
                    writeln!(file, "{}", std::process::id())?;
                    file.sync_all()?;
                    return Ok(Self {
                        path: path.to_path_buf(),
                    });
                }
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists && attempt == 0 => {
                    let owner = fs::read_to_string(path)
                        .ok()
                        .and_then(|value| value.trim().parse::<u32>().ok());
                    if owner.is_some_and(process_is_alive) {
                        anyhow::bail!(
                            "PathRisk runtime update is already running: {}",
                            path.display()
                        );
                    }
                    fs::remove_file(path).with_context(|| {
                        format!("failed to recover stale PathRisk lock {}", path.display())
                    })?;
                }
                Err(error) => {
                    return Err(error).with_context(|| {
                        format!(
                            "PathRisk runtime update is already running: {}",
                            path.display()
                        )
                    });
                }
            }
        }
        unreachable!("PathRisk runtime lock acquisition attempts are bounded")
    }
}

impl Drop for RuntimeLock {
    fn drop(&mut self) {
        let owns_lock = fs::read_to_string(&self.path)
            .ok()
            .and_then(|value| value.trim().parse::<u32>().ok())
            == Some(std::process::id());
        if owns_lock {
            let _ = fs::remove_file(&self.path);
        }
    }
}

#[cfg(unix)]
fn process_is_alive(pid: u32) -> bool {
    unsafe extern "C" {
        fn kill(pid: i32, signal: i32) -> i32;
    }
    if pid > i32::MAX as u32 {
        return false;
    }
    let result = unsafe { kill(pid as i32, 0) };
    result == 0 || std::io::Error::last_os_error().raw_os_error() == Some(1)
}

#[cfg(not(unix))]
fn process_is_alive(_pid: u32) -> bool {
    false
}

#[cfg(test)]
mod lock_tests {
    use super::RuntimeLock;
    use std::{fs, path::PathBuf};

    #[test]
    fn stale_owner_is_recovered_but_live_owner_is_not_stolen() {
        let root = std::env::temp_dir().join(format!(
            "path-risk-lock-{}-{}",
            std::process::id(),
            std::thread::current().name().unwrap_or("test")
        ));
        let path: PathBuf = root.join("runtime.lock");
        fs::create_dir_all(&root).unwrap();
        fs::write(&path, "999999999\n").unwrap();
        let recovered = RuntimeLock::acquire(&path).expect("recover stale lock");
        assert_eq!(
            fs::read_to_string(&path).unwrap().trim(),
            std::process::id().to_string()
        );
        drop(recovered);
        assert!(!path.exists());

        fs::write(&path, format!("{}\n", std::process::id())).unwrap();
        assert!(RuntimeLock::acquire(&path).is_err());
        fs::remove_file(&path).unwrap();
        fs::remove_dir_all(root).unwrap();
    }
}
