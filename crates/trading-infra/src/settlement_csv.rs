use std::{
    collections::HashSet,
    fs::File,
    io::{BufRead, BufReader},
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

use anyhow::{Context, ensure};

#[derive(Debug, Default)]
pub struct CsvDeliveryIndex {
    ids: Option<HashSet<String>>,
}

impl CsvDeliveryIndex {
    fn contains(&mut self, path: &Path, id_columns: &[&str], key: &str) -> anyhow::Result<bool> {
        if self.ids.is_none() {
            self.ids = Some(load_csv_composite_ids(path, id_columns)?);
        }
        Ok(self
            .ids
            .as_ref()
            .is_some_and(|existing| existing.contains(key)))
    }

    pub fn deliver_once(
        &mut self,
        path: &Path,
        id_columns: &[&str],
        key: &str,
        deliver: impl FnOnce() -> anyhow::Result<()>,
    ) -> anyhow::Result<bool> {
        let already_present = self.contains(path, id_columns, key)?;
        if !already_present {
            deliver()?;
            self.ids
                .get_or_insert_with(HashSet::new)
                .insert(key.to_string());
        }
        Ok(already_present)
    }
}

pub fn load_csv_ids(path: &Path, id_column: &str) -> anyhow::Result<HashSet<String>> {
    load_csv_composite_ids(path, &[id_column])
}

pub fn load_csv_composite_ids(path: &Path, id_columns: &[&str]) -> anyhow::Result<HashSet<String>> {
    let mut ids = HashSet::new();
    for source in settlement_sources(path)? {
        if source
            .extension()
            .is_some_and(|extension| extension == "gz")
        {
            let mut child = Command::new("gzip")
                .args(["-cd"])
                .arg(&source)
                .stdout(Stdio::piped())
                .spawn()
                .with_context(|| format!("failed to read gzip archive {}", source.display()))?;
            let stdout = child.stdout.take().context("gzip stdout unavailable")?;
            read_ids(BufReader::new(stdout), &source, id_columns, &mut ids)?;
            let status = child.wait()?;
            ensure!(
                status.success(),
                "gzip failed to read settlement archive {}",
                source.display()
            );
        } else {
            let file = File::open(&source)
                .with_context(|| format!("failed to open {}", source.display()))?;
            read_ids(BufReader::new(file), &source, id_columns, &mut ids)?;
        }
    }
    Ok(ids)
}

pub fn load_csv_max_usize_pair(
    path: &Path,
    first_column: &str,
    second_column: &str,
) -> anyhow::Result<(usize, usize)> {
    let mut maximum = (0, 0);
    for source in settlement_sources(path)? {
        if source
            .extension()
            .is_some_and(|extension| extension == "gz")
        {
            let mut child = Command::new("gzip")
                .args(["-cd"])
                .arg(&source)
                .stdout(Stdio::piped())
                .spawn()
                .with_context(|| format!("failed to read gzip archive {}", source.display()))?;
            let stdout = child.stdout.take().context("gzip stdout unavailable")?;
            read_max_usize_pair(
                BufReader::new(stdout),
                &source,
                first_column,
                second_column,
                &mut maximum,
            )?;
            let status = child.wait()?;
            ensure!(
                status.success(),
                "gzip failed to read settlement archive {}",
                source.display()
            );
        } else {
            let file = File::open(&source)
                .with_context(|| format!("failed to open {}", source.display()))?;
            read_max_usize_pair(
                BufReader::new(file),
                &source,
                first_column,
                second_column,
                &mut maximum,
            )?;
        }
    }
    Ok(maximum)
}

fn read_max_usize_pair<R: BufRead>(
    reader: R,
    source: &Path,
    first_column: &str,
    second_column: &str,
    maximum: &mut (usize, usize),
) -> anyhow::Result<()> {
    let mut lines = reader.lines();
    let Some(header) = lines.next().transpose()? else {
        return Ok(());
    };
    let headers = crate::storage::csv::parse_line(&header);
    let Some(first_index) = headers.iter().position(|column| column == first_column) else {
        return Ok(());
    };
    let Some(second_index) = headers.iter().position(|column| column == second_column) else {
        return Ok(());
    };
    for line in lines {
        let fields = crate::storage::csv::parse_line(
            &line.with_context(|| format!("failed to read {}", source.display()))?,
        );
        let pair = fields
            .get(first_index)
            .and_then(|value| value.parse::<usize>().ok())
            .zip(
                fields
                    .get(second_index)
                    .and_then(|value| value.parse::<usize>().ok()),
            );
        if let Some(pair) = pair
            && (pair.0 > maximum.0 || (pair.0 == maximum.0 && pair.1 > maximum.1))
        {
            *maximum = pair;
        }
    }
    Ok(())
}

fn read_ids<R: BufRead>(
    reader: R,
    source: &Path,
    id_columns: &[&str],
    ids: &mut HashSet<String>,
) -> anyhow::Result<()> {
    let mut lines = reader.lines();
    let Some(header) = lines.next().transpose()? else {
        return Ok(());
    };
    let headers = crate::storage::csv::parse_line(&header);
    let indexes = id_columns
        .iter()
        .map(|id_column| headers.iter().position(|column| column == id_column))
        .collect::<Option<Vec<_>>>()
        .unwrap_or_default();
    if indexes.len() != id_columns.len() {
        return Ok(());
    }
    for line in lines {
        let fields = crate::storage::csv::parse_line(
            &line.with_context(|| format!("failed to read {}", source.display()))?,
        );
        let components = indexes
            .iter()
            .filter_map(|index| fields.get(*index).filter(|value| !value.is_empty()))
            .cloned()
            .collect::<Vec<_>>();
        if components.len() == indexes.len() {
            ids.insert(components.join("|"));
        }
    }
    Ok(())
}

fn settlement_sources(active_path: &Path) -> anyhow::Result<Vec<PathBuf>> {
    let parent = active_path.parent().unwrap_or_else(|| Path::new("."));
    if !parent.exists() {
        return Ok(Vec::new());
    }
    let active_name = active_path
        .file_name()
        .and_then(|name| name.to_str())
        .with_context(|| format!("invalid settlement path {}", active_path.display()))?;
    let archive_prefix = format!("{active_name}.");
    let legacy_prefix = active_path
        .file_stem()
        .and_then(|name| name.to_str())
        .map(|stem| format!("{stem}.legacy."));
    let mut sources = std::fs::read_dir(parent)?
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|candidate| {
            let Some(name) = candidate.file_name().and_then(|name| name.to_str()) else {
                return false;
            };
            name == active_name
                || name.starts_with(&archive_prefix)
                || legacy_prefix
                    .as_ref()
                    .is_some_and(|prefix| name.starts_with(prefix))
        })
        .collect::<Vec<_>>();
    sources.sort();
    Ok(sources)
}

#[cfg(test)]
mod tests {
    use std::process::Command;

    use super::{CsvDeliveryIndex, load_csv_composite_ids, load_csv_ids};

    #[test]
    fn delivery_index_loads_once_and_tracks_successful_writes_in_memory() {
        let path = std::env::temp_dir().join(format!(
            "settlement-delivery-index-{}-{}.csv",
            std::process::id(),
            chrono::Utc::now().timestamp_nanos_opt().unwrap_or_default()
        ));
        std::fs::write(&path, "settlement_id\nexisting\n").expect("write fixture");
        let mut index = CsvDeliveryIndex::default();

        assert!(
            index
                .deliver_once(&path, &["settlement_id"], "existing", || Ok(()))
                .unwrap()
        );
        std::fs::remove_file(&path).expect("remove fixture after initial load");
        assert!(
            index
                .deliver_once(&path, &["settlement_id"], "existing", || Ok(()))
                .unwrap()
        );
        assert!(
            !index
                .deliver_once(&path, &["settlement_id"], "new", || Ok(()))
                .unwrap()
        );
        assert!(
            index
                .deliver_once(&path, &["settlement_id"], "new", || Ok(()))
                .unwrap()
        );
    }

    #[test]
    fn delivery_index_records_only_successful_delivery_and_skips_duplicates() {
        let path = std::env::temp_dir().join(format!(
            "settlement-deliver-once-{}-{}.csv",
            std::process::id(),
            chrono::Utc::now().timestamp_nanos_opt().unwrap_or_default()
        ));
        let mut index = CsvDeliveryIndex::default();
        let mut attempts = 0;

        let failure = index.deliver_once(&path, &["settlement_id"], "sample", || {
            attempts += 1;
            anyhow::bail!("simulated write failure")
        });
        assert!(failure.is_err());

        assert_eq!(
            index
                .deliver_once(&path, &["settlement_id"], "sample", || {
                    attempts += 1;
                    Ok(())
                })
                .unwrap(),
            false
        );
        assert_eq!(
            index
                .deliver_once(&path, &["settlement_id"], "sample", || {
                    attempts += 1;
                    Ok(())
                })
                .unwrap(),
            true
        );
        assert_eq!(attempts, 2);
    }

    #[test]
    fn loads_unique_ids_by_named_column() {
        let path = std::env::temp_dir().join(format!(
            "settlement-reconcile-{}-{}.csv",
            std::process::id(),
            chrono::Utc::now().timestamp_nanos_opt().unwrap_or_default()
        ));
        std::fs::write(&path, "outcome,settlement_id\nWIN,s1\nLOSS,s1\nWIN,s2\n")
            .expect("write fixture");

        let ids = load_csv_ids(&path, "settlement_id").expect("load ids");

        assert_eq!(ids.len(), 2);
        assert!(ids.contains("s1"));
        assert!(ids.contains("s2"));
    }

    #[test]
    fn loads_composite_ids_without_colliding_horizons() {
        let path = std::env::temp_dir().join(format!(
            "settlement-reconcile-composite-{}-{}.csv",
            std::process::id(),
            chrono::Utc::now().timestamp_nanos_opt().unwrap_or_default()
        ));
        std::fs::write(
            &path,
            "observation_id,horizon_sec\nsample-a,60\nsample-a,600\n",
        )
        .expect("write fixture");

        let ids =
            load_csv_composite_ids(&path, &["observation_id", "horizon_sec"]).expect("load ids");

        assert!(ids.contains("sample-a|60"));
        assert!(ids.contains("sample-a|600"));
    }

    #[test]
    fn loads_ids_from_compressed_rotation_and_legacy_archive() {
        let root = std::env::temp_dir().join(format!(
            "settlement-reconcile-archives-{}-{}",
            std::process::id(),
            chrono::Utc::now().timestamp_nanos_opt().unwrap_or_default()
        ));
        std::fs::create_dir_all(&root).expect("create root");
        let active = root.join("markouts.csv");
        let rotated = root.join("markouts.csv.1");
        let legacy = root.join("markouts.legacy.20260729000000.csv");
        std::fs::write(&active, "settlement_id\nactive\n").expect("write active");
        std::fs::write(&rotated, "settlement_id\nrotated\n").expect("write rotated");
        std::fs::write(&legacy, "settlement_id\nlegacy\n").expect("write legacy");
        assert!(
            Command::new("gzip")
                .arg("-f")
                .arg(&rotated)
                .status()
                .expect("run gzip")
                .success()
        );

        let ids = load_csv_ids(&active, "settlement_id").expect("load archive-aware ids");
        let _ = std::fs::remove_dir_all(root);

        assert_eq!(ids.len(), 3);
        assert!(ids.contains("active"));
        assert!(ids.contains("rotated"));
        assert!(ids.contains("legacy"));
    }
}
