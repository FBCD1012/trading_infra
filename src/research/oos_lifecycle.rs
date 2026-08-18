use std::{
    fs,
    path::{Path, PathBuf},
};

use anyhow::{Context, ensure};
use serde::{Serialize, de::DeserializeOwned};
use trading_infra::storage::{atomic_json, managed_csv};

#[derive(Debug, Clone)]
pub struct OosRuntimeLayout {
    root: PathBuf,
    state_file: PathBuf,
    report_file: PathBuf,
}

impl OosRuntimeLayout {
    pub fn new(
        root: impl AsRef<Path>,
        state_file: impl AsRef<Path>,
        report_file: impl AsRef<Path>,
    ) -> Self {
        Self {
            root: root.as_ref().to_path_buf(),
            state_file: state_file.as_ref().to_path_buf(),
            report_file: report_file.as_ref().to_path_buf(),
        }
    }

    pub fn path(&self, relative: impl AsRef<Path>) -> PathBuf {
        self.root.join(relative)
    }

    pub fn ensure_empty_output_dir(&self) -> anyhow::Result<()> {
        if self.root.exists() {
            ensure!(
                fs::read_dir(&self.root)
                    .with_context(|| format!("failed to inspect {}", self.root.display()))?
                    .next()
                    .is_none(),
                "output directory is not empty: {}",
                self.root.display()
            );
        } else {
            fs::create_dir_all(&self.root)
                .with_context(|| format!("failed to create {}", self.root.display()))?;
        }
        Ok(())
    }

    pub fn initialize_csv_set(&self, files: &[(&str, &str)]) -> anyhow::Result<()> {
        for (file, header) in files {
            managed_csv::initialize_new(&self.path(file), header)
                .with_context(|| format!("failed to initialize {}", self.path(file).display()))?;
        }
        Ok(())
    }

    pub fn load_json<T: DeserializeOwned>(&self, file: &str, label: &str) -> anyhow::Result<T> {
        let path = self.path(file);
        let bytes = fs::read(&path)
            .with_context(|| format!("failed to read {label} at {}", path.display()))?;
        serde_json::from_slice(&bytes)
            .with_context(|| format!("failed to parse {label} at {}", path.display()))
    }

    pub fn persist_json_pair<A: Serialize + ?Sized, B: Serialize + ?Sized>(
        &self,
        first: (&A, &str),
        second: (&B, &str),
    ) -> anyhow::Result<()> {
        self.persist_named_json(first.0, first.1)?;
        self.persist_named_json(second.0, second.1)
    }

    pub fn persist_json_pair_buffered<A: Serialize + ?Sized, B: Serialize + ?Sized>(
        &self,
        first: (&A, &str),
        second: (&B, &str),
    ) -> anyhow::Result<()> {
        self.persist_named_json_buffered(first.0, first.1)?;
        self.persist_named_json_buffered(second.0, second.1)
    }

    fn persist_named_json<T: Serialize + ?Sized>(
        &self,
        value: &T,
        artifact: &str,
    ) -> anyhow::Result<()> {
        let relative = match artifact {
            "state" => &self.state_file,
            "report" => &self.report_file,
            _ => anyhow::bail!("unknown OOS JSON artifact {artifact}"),
        };
        atomic_json::write_pretty_durable(&self.path(relative), value)
            .with_context(|| format!("failed to persist {artifact}"))
    }

    fn persist_named_json_buffered<T: Serialize + ?Sized>(
        &self,
        value: &T,
        artifact: &str,
    ) -> anyhow::Result<()> {
        let relative = match artifact {
            "state" => &self.state_file,
            "report" => &self.report_file,
            _ => anyhow::bail!("unknown OOS JSON artifact {artifact}"),
        };
        atomic_json::write_pretty(&self.path(relative), value)
            .with_context(|| format!("failed to persist {artifact}"))
    }
}
