use std::{
    collections::HashSet,
    fs::File,
    io::{BufRead, BufReader},
    path::{Path, PathBuf},
};

use anyhow::ensure;

use crate::crowd_entry::{
    advice::{ADVICE_VERSION, StructuralAdviceV1},
    advice_recorder::ADVICE_CSV_HEADER,
    contract::RegisteredContract,
    features::FEATURE_VERSION,
};
use trading_infra::storage::managed_csv::{CsvHeaderPolicy, append_csv_row, initialize_csv};

pub const CONTRACT_FORECAST_SCHEMA_VERSION: &str = "crowd_entry_contract_forecast.v3";
pub const CONTRACT_FORECAST_CSV_HEADER: &str = "schema_version,feature_version,probability_version,contract_id,forecast_id,signal_ts_ms,window_start_ms,target_ts_ms,entry_price,crowd_direction,p_crowd_long,p_crowd_short,p_crowd_inactive,primary_zone_id,primary_zone_lower,primary_zone_upper,primary_zone_sources,resonance_zone_ids,initial_conflict_zone_ids,primary_feature_snapshot_json";

#[derive(Debug, Clone, PartialEq)]
pub struct ContractForecastCsvRow {
    pub schema_version: String,
    pub feature_version: String,
    pub probability_version: String,
    pub contract_id: String,
    pub forecast_id: String,
    pub signal_ts_ms: i64,
    pub window_start_ms: i64,
    pub target_ts_ms: i64,
    pub entry_price: f64,
    pub crowd_direction: String,
    pub p_crowd_long: f64,
    pub p_crowd_short: f64,
    pub p_crowd_inactive: f64,
    pub primary_zone_id: String,
    pub primary_zone_lower: f64,
    pub primary_zone_upper: f64,
    pub primary_zone_sources: String,
    pub resonance_zone_ids: String,
    pub initial_conflict_zone_ids: String,
    pub primary_feature_snapshot_json: String,
}

impl ContractForecastCsvRow {
    pub fn from_registered(contract: &RegisteredContract) -> anyhow::Result<Self> {
        let primary = &contract.primary;
        Ok(Self {
            schema_version: CONTRACT_FORECAST_SCHEMA_VERSION.to_owned(),
            feature_version: FEATURE_VERSION.to_owned(),
            probability_version: crate::crowd_entry::probability::CROWD_PROBABILITY_VERSION
                .to_owned(),
            contract_id: contract.contract_id.as_str().to_owned(),
            forecast_id: contract.forecast_id.as_str().to_owned(),
            signal_ts_ms: contract.signal_ts_ms,
            window_start_ms: contract.window_start_ms,
            target_ts_ms: contract.target_ts_ms,
            entry_price: contract.entry_price,
            crowd_direction: primary.draft.direction.as_str().to_owned(),
            p_crowd_long: primary.draft.crowd_probabilities.p_long,
            p_crowd_short: primary.draft.crowd_probabilities.p_short,
            p_crowd_inactive: primary.draft.crowd_probabilities.p_inactive,
            primary_zone_id: primary.draft.zone_id.as_str().to_owned(),
            primary_zone_lower: primary.draft.zone.lower,
            primary_zone_upper: primary.draft.zone.upper,
            primary_zone_sources: sources(primary),
            resonance_zone_ids: contract
                .resonance
                .iter()
                .map(|candidate| candidate.draft.zone_id.as_str())
                .collect::<Vec<_>>()
                .join("|"),
            initial_conflict_zone_ids: contract
                .initial_conflicts
                .iter()
                .map(|candidate| candidate.draft.zone_id.as_str())
                .collect::<Vec<_>>()
                .join("|"),
            primary_feature_snapshot_json: serde_json::to_string(&primary.features)?,
        })
    }

    fn fields(&self) -> Vec<String> {
        vec![
            self.schema_version.clone(),
            self.feature_version.clone(),
            self.probability_version.clone(),
            self.contract_id.clone(),
            self.forecast_id.clone(),
            self.signal_ts_ms.to_string(),
            self.window_start_ms.to_string(),
            self.target_ts_ms.to_string(),
            self.entry_price.to_string(),
            self.crowd_direction.clone(),
            self.p_crowd_long.to_string(),
            self.p_crowd_short.to_string(),
            self.p_crowd_inactive.to_string(),
            self.primary_zone_id.clone(),
            self.primary_zone_lower.to_string(),
            self.primary_zone_upper.to_string(),
            self.primary_zone_sources.clone(),
            self.resonance_zone_ids.clone(),
            self.initial_conflict_zone_ids.clone(),
            self.primary_feature_snapshot_json.clone(),
        ]
    }
}

fn sources(candidate: &crate::crowd_entry::contract::ContractCandidate) -> String {
    candidate
        .draft
        .sources
        .iter()
        .map(|source| source.as_str())
        .collect::<Vec<_>>()
        .join("|")
}

#[derive(Debug)]
pub struct ContractForecastRecorder {
    path: PathBuf,
    delivered: HashSet<String>,
    delivered_windows: HashSet<String>,
}

impl ContractForecastRecorder {
    pub fn open(path: impl AsRef<Path>) -> anyhow::Result<Self> {
        let path = path.as_ref().to_path_buf();
        initialize_csv(
            &path,
            CONTRACT_FORECAST_CSV_HEADER,
            CsvHeaderPolicy::RotateTimestampedLegacyExtensionOnMismatch,
        )?;
        let delivered = load_column(&path, "forecast_id")?;
        let delivered_windows = load_column(&path, "window_start_ms")?;
        Ok(Self {
            path,
            delivered,
            delivered_windows,
        })
    }

    pub fn append(&mut self, row: &ContractForecastCsvRow) -> anyhow::Result<bool> {
        ensure!(
            row.schema_version == CONTRACT_FORECAST_SCHEMA_VERSION,
            "unsupported contract forecast schema {}",
            row.schema_version
        );
        if self.delivered.contains(&row.forecast_id) {
            return Ok(false);
        }
        append_csv_row(
            &self.path,
            CONTRACT_FORECAST_CSV_HEADER,
            &row.fields(),
            CsvHeaderPolicy::RotateTimestampedLegacyExtensionOnMismatch,
        )?;
        self.delivered.insert(row.forecast_id.clone());
        self.delivered_windows
            .insert(row.window_start_ms.to_string());
        Ok(true)
    }

    pub fn contains_window(&self, window_start_ms: i64) -> bool {
        self.delivered_windows
            .contains(&window_start_ms.to_string())
    }
}

#[derive(Debug)]
pub struct ContractAdviceRecorder {
    path: PathBuf,
    delivered: HashSet<String>,
}

impl ContractAdviceRecorder {
    pub fn open(path: impl AsRef<Path>) -> anyhow::Result<Self> {
        let path = path.as_ref().to_path_buf();
        initialize_csv(
            &path,
            ADVICE_CSV_HEADER,
            CsvHeaderPolicy::RotateTimestampedLegacyExtensionOnMismatch,
        )?;
        let delivered = load_column(&path, "forecast_id")?;
        Ok(Self { path, delivered })
    }

    pub fn append(&mut self, advice: &StructuralAdviceV1) -> anyhow::Result<bool> {
        ensure!(
            advice.advice_version == ADVICE_VERSION,
            "unsupported contract advice version {}",
            advice.advice_version
        );
        if self.delivered.contains(&advice.forecast_id) {
            return Ok(false);
        }
        append_csv_row(
            &self.path,
            ADVICE_CSV_HEADER,
            &advice_fields(advice),
            CsvHeaderPolicy::RotateTimestampedLegacyExtensionOnMismatch,
        )?;
        self.delivered.insert(advice.forecast_id.clone());
        Ok(true)
    }
}

fn advice_fields(advice: &StructuralAdviceV1) -> Vec<String> {
    vec![
        advice.advice_version.clone(),
        advice.forecast_id.clone(),
        advice.zone_id.clone(),
        advice.signal_ts_ms.to_string(),
        advice.target_ts_ms.to_string(),
        advice.crowd_direction.as_str().to_owned(),
        advice.crowd_strength.to_string(),
        advice.price_response.to_string(),
        advice.depth_pressure_response.to_string(),
        advice.withdrawal_response.to_string(),
        advice.market_response.to_string(),
        advice.data_quality.to_string(),
        advice.structural_up_probability.to_string(),
        advice.structural_down_probability.to_string(),
        advice.calibrated.to_string(),
        advice.action.as_str().to_owned(),
        advice
            .recommended_direction
            .map(|direction| direction.as_str().to_owned())
            .unwrap_or_default(),
        advice.reason_codes.join("|"),
        advice.missing_data_codes.join("|"),
    ]
}

fn load_column(path: &Path, column: &str) -> anyhow::Result<HashSet<String>> {
    let Ok(file) = File::open(path) else {
        return Ok(HashSet::new());
    };
    let mut lines = BufReader::new(file).lines();
    let Some(header) = lines.next().transpose()? else {
        return Ok(HashSet::new());
    };
    let headers = trading_infra::storage::csv::parse_line(&header);
    let Some(index) = headers.iter().position(|field| field == column) else {
        return Ok(HashSet::new());
    };
    let mut values = HashSet::new();
    for line in lines {
        let fields = trading_infra::storage::csv::parse_line(&line?);
        if let Some(value) = fields.get(index).filter(|value| !value.is_empty()) {
            values.insert(value.clone());
        }
    }
    Ok(values)
}

#[cfg(test)]
mod tests {
    use std::fs;

    use chrono::Utc;

    use crate::crowd_entry::{
        advice::{ADVICE_VERSION, AdviceAction, EventContractDirection, StructuralAdviceV1},
        forecast::ForecastDirection,
    };

    use super::{
        CONTRACT_FORECAST_CSV_HEADER, CONTRACT_FORECAST_SCHEMA_VERSION, ContractAdviceRecorder,
        ContractForecastCsvRow, ContractForecastRecorder,
    };

    fn temp_csv(name: &str) -> std::path::PathBuf {
        std::env::temp_dir().join(format!(
            "crowd-entry-contract-{name}-{}-{}.csv",
            std::process::id(),
            Utc::now().timestamp_nanos_opt().unwrap_or_default()
        ))
    }

    fn row(forecast_id: &str) -> ContractForecastCsvRow {
        ContractForecastCsvRow {
            schema_version: CONTRACT_FORECAST_SCHEMA_VERSION.to_owned(),
            feature_version: "crowd_entry_features.v1".to_owned(),
            probability_version: "crowd_entry_probability.v1".to_owned(),
            contract_id: "btc-10m:1200000:1800000".to_owned(),
            forecast_id: forecast_id.to_owned(),
            signal_ts_ms: 1_500_000,
            window_start_ms: 1_200_000,
            target_ts_ms: 1_800_000,
            entry_price: 100_000.0,
            crowd_direction: "long".to_owned(),
            p_crowd_long: 0.8,
            p_crowd_short: 0.1,
            p_crowd_inactive: 0.1,
            primary_zone_id: "primary-zone".to_owned(),
            primary_zone_lower: 99_950.0,
            primary_zone_upper: 100_050.0,
            primary_zone_sources: "round".to_owned(),
            resonance_zone_ids: "resonance-a|resonance-b".to_owned(),
            initial_conflict_zone_ids: String::new(),
            primary_feature_snapshot_json: r#"{"inside_zone":true}"#.to_owned(),
        }
    }

    fn advice(forecast_id: &str) -> StructuralAdviceV1 {
        StructuralAdviceV1 {
            advice_version: ADVICE_VERSION.to_owned(),
            forecast_id: forecast_id.to_owned(),
            zone_id: "primary-zone".to_owned(),
            signal_ts_ms: 1_500_000,
            target_ts_ms: 1_800_000,
            crowd_direction: ForecastDirection::Long,
            crowd_strength: 0.8,
            price_response: 1.0,
            depth_pressure_response: 1.0,
            withdrawal_response: 0.0,
            market_response: 0.8,
            data_quality: 0.9,
            structural_up_probability: 0.6728,
            structural_down_probability: 0.3272,
            calibrated: false,
            action: AdviceAction::FollowUp,
            recommended_direction: Some(EventContractDirection::Up),
            reason_codes: vec!["price_up".to_owned()],
            missing_data_codes: vec!["oi".to_owned()],
        }
    }

    #[test]
    fn v2_forecast_writes_one_contract_row_and_reloads_identity() {
        let path = temp_csv("forecast-restart");
        let row = row("crowd-entry-contract-v2:1200000:1800000");
        let mut recorder = ContractForecastRecorder::open(&path).unwrap();
        assert!(recorder.append(&row).unwrap());
        drop(recorder);

        let mut reopened = ContractForecastRecorder::open(&path).unwrap();
        assert!(reopened.contains_window(1_200_000));
        assert!(!reopened.append(&row).unwrap());

        let contents = fs::read_to_string(&path).unwrap();
        assert_eq!(
            contents.lines().next().unwrap(),
            CONTRACT_FORECAST_CSV_HEADER
        );
        assert_eq!(contents.lines().count(), 2);
        fs::remove_file(path).unwrap();
    }

    #[test]
    fn v2_advice_is_idempotent_by_contract_forecast_id() {
        let path = temp_csv("advice-restart");
        let advice = advice("crowd-entry-contract-v2:1200000:1800000");
        let mut recorder = ContractAdviceRecorder::open(&path).unwrap();
        assert!(recorder.append(&advice).unwrap());
        drop(recorder);

        let mut reopened = ContractAdviceRecorder::open(&path).unwrap();
        assert!(!reopened.append(&advice).unwrap());
        assert_eq!(fs::read_to_string(&path).unwrap().lines().count(), 2);
        fs::remove_file(path).unwrap();
    }
}
