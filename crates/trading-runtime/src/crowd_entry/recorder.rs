use std::path::{Component, Path, PathBuf};

use anyhow::{Context, ensure};

use crate::config::Config;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CrowdEntryOutputLayout {
    pub output_dir: PathBuf,
    pub forecasts_csv: PathBuf,
    pub advice_csv: PathBuf,
    pub paths_csv: PathBuf,
    pub settlements_csv: PathBuf,
    pub advice_settlements_csv: PathBuf,
    pub monte_carlo_input_snapshots_csv: PathBuf,
    pub joint_market_frames_csv: PathBuf,
    pub joint_path_estimates_csv: PathBuf,
    pub joint_path_settlements_csv: PathBuf,
    pub joint_path_runtime_state_json: PathBuf,
    pub dual_shadow_evaluations_csv: PathBuf,
    pub dual_shadow_first_ready_csv: PathBuf,
    pub dual_shadow_comparisons_csv: PathBuf,
    pub dual_shadow_settlements_csv: PathBuf,
    pub dual_shadow_runtime_state_json: PathBuf,
    pub monte_carlo_probabilities_csv: PathBuf,
    pub monte_carlo_settlements_csv: PathBuf,
    pub probability_analysis_samples_csv: PathBuf,
    pub probability_calibration_json: PathBuf,
    pub failure_patterns_json: PathBuf,
    pub crowd_path_probabilities_csv: PathBuf,
    pub crowd_path_settlements_csv: PathBuf,
    pub settlement_database: PathBuf,
    pub candidate_events_jsonl: PathBuf,
    pub probability_paths_jsonl: PathBuf,
    pub formal_signals_jsonl: PathBuf,
    pub path_events_jsonl: PathBuf,
    pub settlements_jsonl: PathBuf,
    pub runtime_state_json: PathBuf,
}

impl CrowdEntryOutputLayout {
    pub fn resolve(output_dir: &Path, config: &Config) -> anyhow::Result<Self> {
        ensure!(
            !output_dir.as_os_str().is_empty(),
            "crowd entry output directory is empty"
        );
        let layout = Self {
            output_dir: output_dir.to_path_buf(),
            forecasts_csv: output_dir.join("signal_forecasts_v1.csv"),
            advice_csv: output_dir.join("signal_advice_v1.csv"),
            paths_csv: output_dir.join("signal_paths_v1.csv"),
            settlements_csv: output_dir.join("signal_settlements_v1.csv"),
            advice_settlements_csv: output_dir.join("signal_advice_settlements_v1.csv"),
            monte_carlo_input_snapshots_csv: output_dir
                .join("signal_monte_carlo_input_snapshots_v1.csv"),
            joint_market_frames_csv: output_dir.join("joint_market_frames_v1.csv"),
            joint_path_estimates_csv: output_dir.join("joint_path_estimates_v1.csv"),
            joint_path_settlements_csv: output_dir.join("joint_path_settlements_v1.csv"),
            joint_path_runtime_state_json: output_dir.join("joint_path_runtime_state_v1.json"),
            dual_shadow_evaluations_csv: output_dir.join("dual_shadow_evaluations_v1.csv"),
            dual_shadow_first_ready_csv: output_dir.join("dual_shadow_first_ready_v1.csv"),
            dual_shadow_comparisons_csv: output_dir.join("dual_shadow_comparisons_v1.csv"),
            dual_shadow_settlements_csv: output_dir.join("dual_shadow_settlements_v1.csv"),
            dual_shadow_runtime_state_json: output_dir.join("dual_shadow_runtime_state_v1.json"),
            monte_carlo_probabilities_csv: output_dir
                .join("signal_monte_carlo_probabilities_v1.csv"),
            monte_carlo_settlements_csv: output_dir.join("signal_monte_carlo_settlements_v1.csv"),
            probability_analysis_samples_csv: output_dir
                .join("probability_analysis_samples_v1.csv"),
            probability_calibration_json: output_dir.join("probability_calibration_v1.json"),
            failure_patterns_json: output_dir.join("failure_patterns_v1.json"),
            crowd_path_probabilities_csv: output_dir.join("signal_crowd_path_probabilities_v1.csv"),
            crowd_path_settlements_csv: output_dir.join("signal_crowd_path_settlements_v1.csv"),
            settlement_database: output_dir.join("signal_settlement_control_v1.sqlite3"),
            candidate_events_jsonl: output_dir.join("candidate_events.jsonl"),
            probability_paths_jsonl: output_dir.join("probability_paths.jsonl"),
            formal_signals_jsonl: output_dir.join("formal_signals.jsonl"),
            path_events_jsonl: output_dir.join("path_events.jsonl"),
            settlements_jsonl: output_dir.join("settlements.jsonl"),
            runtime_state_json: output_dir.join("runtime_state.json"),
        };
        let owned_paths = [
            &layout.output_dir,
            &layout.forecasts_csv,
            &layout.advice_csv,
            &layout.paths_csv,
            &layout.settlements_csv,
            &layout.advice_settlements_csv,
            &layout.monte_carlo_input_snapshots_csv,
            &layout.joint_market_frames_csv,
            &layout.joint_path_estimates_csv,
            &layout.joint_path_settlements_csv,
            &layout.joint_path_runtime_state_json,
            &layout.dual_shadow_evaluations_csv,
            &layout.dual_shadow_first_ready_csv,
            &layout.dual_shadow_comparisons_csv,
            &layout.dual_shadow_settlements_csv,
            &layout.dual_shadow_runtime_state_json,
            &layout.monte_carlo_probabilities_csv,
            &layout.monte_carlo_settlements_csv,
            &layout.probability_analysis_samples_csv,
            &layout.probability_calibration_json,
            &layout.failure_patterns_json,
            &layout.crowd_path_probabilities_csv,
            &layout.crowd_path_settlements_csv,
            &layout.settlement_database,
            &layout.candidate_events_jsonl,
            &layout.probability_paths_jsonl,
            &layout.formal_signals_jsonl,
            &layout.path_events_jsonl,
            &layout.settlements_jsonl,
            &layout.runtime_state_json,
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
                key.ends_with("_path") || key.ends_with("_dir") || key.ends_with("_template")
            }) && !path.trim().is_empty() =>
        {
            output.push(PathBuf::from(path));
        }
        _ => {}
    }
}

pub(crate) fn normalize_path(path: &Path) -> anyhow::Result<PathBuf> {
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
