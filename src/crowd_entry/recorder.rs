use std::{
    collections::HashSet,
    fs::File,
    io::{BufRead, BufReader},
    path::{Component, Path, PathBuf},
};

use anyhow::{Context, ensure};

use crate::{
    app::csv_writer::{CsvHeaderPolicy, append_csv_row, initialize_csv},
    config::Config,
};

pub const FORECAST_SCHEMA_VERSION: &str = "crowd_entry_forecast.v1";
pub const FORECAST_CSV_HEADER: &str = "schema_version,feature_version,intensity_version,forecast_id,zone_id,signal_ts_ms,window_start_ms,target_ts_ms,entry_price,zone_center,zone_lower,zone_upper,zone_sources,direction,long_score,short_score,confidence,registration_blockers,long_reason_codes,short_reason_codes,feature_snapshot_json";

#[derive(Debug, Clone, PartialEq)]
pub struct ForecastCsvRow {
    pub schema_version: String,
    pub feature_version: String,
    pub intensity_version: String,
    pub forecast_id: String,
    pub zone_id: String,
    pub signal_ts_ms: i64,
    pub window_start_ms: i64,
    pub target_ts_ms: i64,
    pub entry_price: f64,
    pub zone_center: f64,
    pub zone_lower: f64,
    pub zone_upper: f64,
    pub zone_sources: String,
    pub direction: String,
    pub long_score: u8,
    pub short_score: u8,
    pub confidence: String,
    pub registration_blockers: String,
    pub long_reason_codes: String,
    pub short_reason_codes: String,
    pub feature_snapshot_json: String,
}

impl ForecastCsvRow {
    fn fields(&self) -> Vec<String> {
        vec![
            self.schema_version.clone(),
            self.feature_version.clone(),
            self.intensity_version.clone(),
            self.forecast_id.clone(),
            self.zone_id.clone(),
            self.signal_ts_ms.to_string(),
            self.window_start_ms.to_string(),
            self.target_ts_ms.to_string(),
            self.entry_price.to_string(),
            self.zone_center.to_string(),
            self.zone_lower.to_string(),
            self.zone_upper.to_string(),
            self.zone_sources.clone(),
            self.direction.clone(),
            self.long_score.to_string(),
            self.short_score.to_string(),
            self.confidence.clone(),
            self.registration_blockers.clone(),
            self.long_reason_codes.clone(),
            self.short_reason_codes.clone(),
            self.feature_snapshot_json.clone(),
        ]
    }
}

#[derive(Debug)]
pub struct ForecastRecorder {
    path: PathBuf,
    delivered: HashSet<String>,
    delivered_zones: HashSet<String>,
}

impl ForecastRecorder {
    pub fn open(path: impl AsRef<Path>) -> anyhow::Result<Self> {
        let path = path.as_ref().to_path_buf();
        initialize_csv(
            &path,
            FORECAST_CSV_HEADER,
            CsvHeaderPolicy::RotateTimestampedLegacyExtensionOnMismatch,
        )?;
        let (delivered, delivered_zones) = load_forecast_identities(&path)?;
        Ok(Self {
            path,
            delivered,
            delivered_zones,
        })
    }

    pub fn append(&mut self, row: &ForecastCsvRow) -> anyhow::Result<bool> {
        ensure!(
            row.schema_version == FORECAST_SCHEMA_VERSION,
            "unsupported crowd-entry forecast schema {}",
            row.schema_version
        );
        if self.delivered.contains(&row.forecast_id) || self.delivered_zones.contains(&row.zone_id)
        {
            return Ok(false);
        }
        append_csv_row(
            &self.path,
            FORECAST_CSV_HEADER,
            &row.fields(),
            CsvHeaderPolicy::RotateTimestampedLegacyExtensionOnMismatch,
        )?;
        self.delivered.insert(row.forecast_id.clone());
        self.delivered_zones.insert(row.zone_id.clone());
        Ok(true)
    }

    pub fn contains_zone_id(&self, zone_id: &str) -> bool {
        self.delivered_zones.contains(zone_id)
    }
}

fn load_forecast_identities(path: &Path) -> anyhow::Result<(HashSet<String>, HashSet<String>)> {
    let Ok(file) = File::open(path) else {
        return Ok((HashSet::new(), HashSet::new()));
    };
    let mut lines = BufReader::new(file).lines();
    let Some(header) = lines.next().transpose()? else {
        return Ok((HashSet::new(), HashSet::new()));
    };
    let headers = crate::storage::csv::parse_line(&header);
    let Some(id_index) = headers.iter().position(|field| field == "forecast_id") else {
        return Ok((HashSet::new(), HashSet::new()));
    };
    let zone_index = headers.iter().position(|field| field == "zone_id");
    let mut ids = HashSet::new();
    let mut zones = HashSet::new();
    for line in lines {
        let fields = crate::storage::csv::parse_line(&line?);
        if let Some(id) = fields.get(id_index).filter(|id| !id.is_empty()) {
            ids.insert(id.clone());
        }
        if let Some(zone) = zone_index
            .and_then(|index| fields.get(index))
            .filter(|zone| !zone.is_empty())
        {
            zones.insert(zone.clone());
        }
    }
    Ok((ids, zones))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CrowdEntryOutputLayout {
    pub output_dir: PathBuf,
    pub forecasts_csv: PathBuf,
    pub advice_csv: PathBuf,
    pub paths_csv: PathBuf,
    pub settlements_csv: PathBuf,
    pub advice_settlements_csv: PathBuf,
    pub monte_carlo_input_snapshots_csv: PathBuf,
    pub monte_carlo_probabilities_csv: PathBuf,
    pub monte_carlo_settlements_csv: PathBuf,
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
            monte_carlo_probabilities_csv: output_dir
                .join("signal_monte_carlo_probabilities_v1.csv"),
            monte_carlo_settlements_csv: output_dir.join("signal_monte_carlo_settlements_v1.csv"),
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
            &layout.monte_carlo_probabilities_csv,
            &layout.monte_carlo_settlements_csv,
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

#[cfg(test)]
mod tests {
    use std::{fs, path::Path};

    use chrono::Utc;

    use crate::config::Config;

    use super::{CrowdEntryOutputLayout, FORECAST_CSV_HEADER, ForecastCsvRow, ForecastRecorder};

    fn temp_csv(name: &str) -> std::path::PathBuf {
        std::env::temp_dir().join(format!(
            "crowd-entry-{name}-{}-{}.csv",
            std::process::id(),
            Utc::now().timestamp_nanos_opt().unwrap_or_default()
        ))
    }

    fn row(forecast_id: &str) -> ForecastCsvRow {
        ForecastCsvRow {
            schema_version: "crowd_entry_forecast.v1".to_owned(),
            feature_version: "crowd_entry_features.v1".to_owned(),
            intensity_version: "crowd_entry_intensity.v1".to_owned(),
            forecast_id: forecast_id.to_owned(),
            zone_id: "1200000:round:11517:5000".to_owned(),
            signal_ts_ms: 1_500_000,
            window_start_ms: 1_200_000,
            target_ts_ms: 1_800_000,
            entry_price: 100_000.0,
            zone_center: 100_000.0,
            zone_lower: 99_950.0,
            zone_upper: 100_050.0,
            zone_sources: "round|volume_poc".to_owned(),
            direction: "long".to_owned(),
            long_score: 82,
            short_score: 25,
            confidence: "high".to_owned(),
            registration_blockers: String::new(),
            long_reason_codes: "price_inside_zone|positive_cvd".to_owned(),
            short_reason_codes: "price_inside_zone".to_owned(),
            feature_snapshot_json: r#"{"inside_zone":true}"#.to_owned(),
        }
    }

    #[test]
    fn output_layout_rejects_existing_settlement_database() {
        let mut config = Config::default();
        config.settlement.database_path = "logs/signal_settlement_control_v1.sqlite3".to_owned();
        let error = CrowdEntryOutputLayout::resolve(Path::new("logs"), &config)
            .expect_err("shared settlement path must be rejected");

        assert!(
            error
                .to_string()
                .contains("overlaps existing runtime output")
        );
    }

    #[test]
    fn output_layout_owns_separate_advice_files() {
        let config = Config::default();
        let output = std::env::temp_dir().join(format!(
            "crowd-entry-layout-{}-{}",
            std::process::id(),
            Utc::now().timestamp_nanos_opt().unwrap_or_default()
        ));

        let layout = CrowdEntryOutputLayout::resolve(&output, &config).unwrap();

        assert_eq!(layout.forecasts_csv, output.join("signal_forecasts_v1.csv"));
        assert_eq!(layout.advice_csv, output.join("signal_advice_v1.csv"));
        assert_eq!(layout.paths_csv, output.join("signal_paths_v1.csv"));
        assert_eq!(
            layout.settlements_csv,
            output.join("signal_settlements_v1.csv")
        );
        assert_eq!(
            layout.advice_settlements_csv,
            output.join("signal_advice_settlements_v1.csv")
        );
        assert_eq!(
            layout.monte_carlo_probabilities_csv,
            output.join("signal_monte_carlo_probabilities_v1.csv")
        );
        assert_eq!(
            layout.monte_carlo_input_snapshots_csv,
            output.join("signal_monte_carlo_input_snapshots_v1.csv")
        );
        assert_eq!(
            layout.monte_carlo_settlements_csv,
            output.join("signal_monte_carlo_settlements_v1.csv")
        );
        assert_eq!(
            layout.crowd_path_probabilities_csv,
            output.join("signal_crowd_path_probabilities_v1.csv")
        );
        assert_eq!(
            layout.crowd_path_settlements_csv,
            output.join("signal_crowd_path_settlements_v1.csv")
        );
        assert_eq!(
            layout.settlement_database,
            output.join("signal_settlement_control_v1.sqlite3")
        );
        assert_ne!(layout.advice_csv, layout.forecasts_csv);
        assert_ne!(layout.advice_settlements_csv, layout.settlements_csv);
    }

    #[test]
    fn forecast_csv_writes_header_once_and_appends_distinct_zones() {
        let path = temp_csv("append");
        let mut recorder = ForecastRecorder::open(&path).unwrap();
        let mut second_zone = row("forecast-b");
        second_zone.zone_id = "1200000:round:11518:5000".to_owned();

        assert!(recorder.append(&row("forecast-a")).unwrap());
        assert!(recorder.append(&second_zone).unwrap());

        let contents = fs::read_to_string(&path).unwrap();
        assert_eq!(
            contents
                .lines()
                .filter(|line| *line == FORECAST_CSV_HEADER)
                .count(),
            1
        );
        assert_eq!(contents.lines().count(), 3);
        fs::remove_file(path).unwrap();
    }

    #[test]
    fn forecast_csv_is_initialized_before_first_registration() {
        let path = temp_csv("initialize");

        let _recorder = ForecastRecorder::open(&path).unwrap();

        assert_eq!(
            fs::read_to_string(&path).unwrap(),
            format!("{FORECAST_CSV_HEADER}\n")
        );
        fs::remove_file(path).unwrap();
    }

    #[test]
    fn forecast_csv_does_not_append_same_registration_twice() {
        let path = temp_csv("idempotent");
        let mut recorder = ForecastRecorder::open(&path).unwrap();

        assert!(recorder.append(&row("forecast-a")).unwrap());
        drop(recorder);
        let mut recorder = ForecastRecorder::open(&path).unwrap();
        assert!(!recorder.append(&row("forecast-a")).unwrap());

        assert_eq!(fs::read_to_string(&path).unwrap().lines().count(), 2);
        fs::remove_file(path).unwrap();
    }

    #[test]
    fn recorder_reloads_registered_zone_identity() {
        let path = temp_csv("zone-reload");
        let mut recorder = ForecastRecorder::open(&path).unwrap();
        let existing = row("1200000:round:11517:5000:long");
        assert!(recorder.append(&existing).unwrap());
        drop(recorder);

        let mut recorder = ForecastRecorder::open(&path).unwrap();

        assert!(recorder.contains_zone_id(&existing.zone_id));
        let mut opposite = existing.clone();
        opposite.forecast_id = "1200000:round:11517:5000:short".to_owned();
        opposite.direction = "short".to_owned();
        assert!(!recorder.append(&opposite).unwrap());
        fs::remove_file(path).unwrap();
    }

    #[test]
    fn forecast_csv_rotates_incompatible_header() {
        let path = temp_csv("rotate");
        fs::write(&path, "legacy_alpha_header\nold-row\n").unwrap();

        let mut recorder = ForecastRecorder::open(&path).unwrap();
        recorder.append(&row("forecast-a")).unwrap();

        assert!(
            fs::read_to_string(&path)
                .unwrap()
                .starts_with(FORECAST_CSV_HEADER)
        );
        let prefix = format!("{}.", path.file_stem().unwrap().to_string_lossy());
        let legacy_paths = fs::read_dir(path.parent().unwrap())
            .unwrap()
            .filter_map(Result::ok)
            .map(|entry| entry.path())
            .filter(|candidate| {
                candidate != &path
                    && candidate
                        .file_name()
                        .is_some_and(|name| name.to_string_lossy().starts_with(&prefix))
            })
            .collect::<Vec<_>>();
        assert!(!legacy_paths.is_empty());
        fs::remove_file(path).unwrap();
        for legacy in legacy_paths {
            fs::remove_file(legacy).unwrap();
        }
    }

    #[test]
    fn forecast_schema_contains_no_alpha_paper_or_live_fields() {
        let fields = FORECAST_CSV_HEADER.split(',').collect::<Vec<_>>();

        for forbidden in ["alpha_rule", "rule", "stage", "paper", "live"] {
            assert!(!fields.contains(&forbidden));
        }
    }
}
