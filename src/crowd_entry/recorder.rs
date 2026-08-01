use std::path::{Component, Path, PathBuf};

use anyhow::{Context, ensure};

use crate::config::Config;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CrowdEntryOutputLayout {
    pub output_dir: PathBuf,
    pub forecasts_csv: PathBuf,
    pub settlements_csv: PathBuf,
    pub settlement_database: PathBuf,
}

impl CrowdEntryOutputLayout {
    pub fn resolve(output_dir: &Path, config: &Config) -> anyhow::Result<Self> {
        ensure!(
            !output_dir.as_os_str().is_empty(),
            "crowd entry output directory is empty"
        );
        let layout = Self {
            output_dir: output_dir.to_path_buf(),
            forecasts_csv: output_dir.join("forecasts_v1.csv"),
            settlements_csv: output_dir.join("settlements_v1.csv"),
            settlement_database: output_dir.join("settlement_control_v1.sqlite3"),
        };
        let owned_paths = [
            &layout.output_dir,
            &layout.forecasts_csv,
            &layout.settlements_csv,
            &layout.settlement_database,
        ]
        .into_iter()
        .map(|path| normalize_path(path))
        .collect::<anyhow::Result<Vec<_>>>()?;

        let mut configured_paths = Vec::new();
        collect_configured_paths(
            &serde_json::to_value(config).context("serialize config for path isolation")?,
            None,
            &mut configured_paths,
        );
        for configured in configured_paths {
            let configured = normalize_path(&configured)?;
            if owned_paths.iter().any(|owned| owned == &configured) {
                anyhow::bail!(
                    "crowd entry output overlaps existing runtime output: {}",
                    configured.display()
                );
            }
        }
        Ok(layout)
    }
}

fn collect_configured_paths(
    value: &serde_json::Value,
    key: Option<&str>,
    output: &mut Vec<PathBuf>,
) {
    match value {
        serde_json::Value::Object(fields) => {
            for (field, value) in fields {
                collect_configured_paths(value, Some(field), output);
            }
        }
        serde_json::Value::Array(values) => {
            for value in values {
                collect_configured_paths(value, key, output);
            }
        }
        serde_json::Value::String(path)
            if key.is_some_and(|key| {
                key.ends_with("_path")
                    || key.ends_with("_dir")
                    || key.ends_with("_template")
            }) && !path.trim().is_empty() =>
        {
            output.push(PathBuf::from(path));
        }
        _ => {}
    }
}

fn normalize_path(path: &Path) -> anyhow::Result<PathBuf> {
    let absolute = if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir()
            .context("resolve current directory for crowd entry path")?
            .join(path)
    };
    let mut existing = absolute.as_path();
    let mut suffix = Vec::new();
    while !existing.exists() {
        let name = existing
            .file_name()
            .context("crowd entry path has no existing ancestor")?;
        suffix.push(name.to_os_string());
        existing = existing
            .parent()
            .context("crowd entry path has no parent")?;
    }
    let mut normalized = std::fs::canonicalize(existing)
        .with_context(|| format!("failed to resolve path {}", path.display()))?;
    for component in suffix.into_iter().rev() {
        normalized.push(component);
    }
    let mut clean = PathBuf::new();
    for component in normalized.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                clean.pop();
            }
            component => clean.push(component.as_os_str()),
        }
    }
    Ok(clean)
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use crate::config::Config;

    use super::CrowdEntryOutputLayout;

    #[test]
    fn output_layout_rejects_existing_settlement_database() {
        let config = Config::default();
        let error = CrowdEntryOutputLayout::resolve(Path::new("logs"), &config)
            .expect_err("shared settlement path must be rejected");

        assert!(
            error
                .to_string()
                .contains("overlaps existing runtime output")
        );
    }
}
