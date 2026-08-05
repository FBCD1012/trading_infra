use std::{fs, path::PathBuf};

use anyhow::Context;

#[derive(Debug, Default)]
pub(crate) struct MoveJournal {
    moves: Vec<(PathBuf, PathBuf)>,
}

impl MoveJournal {
    pub(crate) fn move_file(
        &mut self,
        source: PathBuf,
        destination: PathBuf,
    ) -> anyhow::Result<()> {
        let parent = destination
            .parent()
            .with_context(|| format!("destination has no parent: {}", destination.display()))?;
        fs::create_dir_all(parent)?;
        fs::rename(&source, &destination).with_context(|| {
            format!(
                "failed to move archive source {} to {}",
                source.display(),
                destination.display()
            )
        })?;
        self.moves.push((source, destination));
        Ok(())
    }

    pub(crate) fn rollback(&mut self) -> anyhow::Result<()> {
        let mut failures = Vec::new();
        for (source, destination) in self.moves.iter().rev() {
            if source.exists() {
                failures.push(format!(
                    "refused to overwrite newly-created active path {}",
                    source.display()
                ));
                continue;
            }
            if !destination.exists() {
                failures.push(format!(
                    "archive rollback source missing {}",
                    destination.display()
                ));
                continue;
            }
            if let Some(parent) = source.parent() {
                fs::create_dir_all(parent)?;
            }
            if let Err(error) = fs::rename(destination, source) {
                failures.push(format!(
                    "{} -> {}: {error}",
                    destination.display(),
                    source.display()
                ));
            }
        }
        if failures.is_empty() {
            self.moves.clear();
            Ok(())
        } else {
            anyhow::bail!("archive rollback failed: {}", failures.join("; "))
        }
    }

    pub(crate) fn commit(&mut self) {
        self.moves.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rollback_restores_files_in_reverse_order() {
        let root = std::env::temp_dir().join(format!(
            "archive-journal-{}-{}",
            std::process::id(),
            chrono::Utc::now().timestamp_nanos_opt().unwrap_or_default()
        ));
        let source = root.join("active/a.txt");
        let destination = root.join("archive/a.txt");
        fs::create_dir_all(source.parent().unwrap()).unwrap();
        fs::write(&source, "original").unwrap();
        let mut journal = MoveJournal::default();
        journal.move_file(source.clone(), destination).unwrap();
        journal.rollback().unwrap();
        assert_eq!(fs::read_to_string(&source).unwrap(), "original");
        fs::remove_dir_all(root).unwrap();
    }
}
