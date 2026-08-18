use std::{
    collections::HashSet,
    fs::File,
    io::{BufRead, BufReader},
    path::{Path, PathBuf},
};

use anyhow::ensure;

use crate::crowd_entry::monte_carlo::{
    MONTE_CARLO_VERSION, MonteCarloEstimateV1, MonteCarloReadiness,
};
use trading_infra::storage::managed_csv::{CsvHeaderPolicy, append_csv_row, initialize_csv};

pub const MONTE_CARLO_PROBABILITY_SCHEMA_VERSION: &str = "crowd_entry_monte_carlo_probability.v1";
pub const MONTE_CARLO_PROBABILITY_CSV_HEADER: &str = "schema_version,contract_id,forecast_id,signal_ts_ms,window_start_ms,target_ts_ms,simulation_version,seed,path_count,valid_path_count,readiness,blockers,window_open_price,signal_price,p_crowd_long,p_crowd_short,p_inactive,p_up,p_down,p_up_ci_low,p_up_ci_high,p_follow_given_long,p_fade_given_long,p_follow_given_short,p_fade_given_short,parameter_snapshot_json";

#[derive(Debug, Clone, PartialEq)]
pub struct MonteCarloProbabilityCsvRow {
    contract_id: String,
    fields: Vec<String>,
}

impl MonteCarloProbabilityCsvRow {
    pub fn new(
        contract_id: &str,
        forecast_id: &str,
        signal_ts_ms: i64,
        window_start_ms: i64,
        target_ts_ms: i64,
        estimate: &MonteCarloEstimateV1,
    ) -> anyhow::Result<Self> {
        ensure!(
            !contract_id.trim().is_empty(),
            "Monte Carlo contract ID is empty"
        );
        ensure!(
            !forecast_id.trim().is_empty(),
            "Monte Carlo forecast ID is empty"
        );
        ensure!(
            target_ts_ms > window_start_ms && signal_ts_ms >= window_start_ms,
            "invalid Monte Carlo contract timestamps"
        );
        ensure!(
            estimate.version == MONTE_CARLO_VERSION,
            "unsupported Monte Carlo version {}",
            estimate.version
        );
        Ok(Self {
            contract_id: contract_id.to_owned(),
            fields: vec![
                MONTE_CARLO_PROBABILITY_SCHEMA_VERSION.to_owned(),
                contract_id.to_owned(),
                forecast_id.to_owned(),
                signal_ts_ms.to_string(),
                window_start_ms.to_string(),
                target_ts_ms.to_string(),
                estimate.version.clone(),
                estimate.seed.to_string(),
                estimate.path_count.to_string(),
                estimate.valid_path_count.to_string(),
                readiness(estimate.readiness).to_owned(),
                estimate.blockers.join("|"),
                estimate.window_open_price.to_string(),
                estimate.signal_price.to_string(),
                optional(estimate.p_crowd_long),
                optional(estimate.p_crowd_short),
                optional(estimate.p_inactive),
                optional(estimate.p_up),
                optional(estimate.p_down),
                optional(estimate.p_up_ci_low),
                optional(estimate.p_up_ci_high),
                optional(estimate.p_follow_given_long),
                optional(estimate.p_fade_given_long),
                optional(estimate.p_follow_given_short),
                optional(estimate.p_fade_given_short),
                serde_json::to_string(&estimate.parameter_snapshot)?,
            ],
        })
    }
}

#[derive(Debug)]
pub struct MonteCarloProbabilityRecorder {
    path: PathBuf,
    delivered: HashSet<String>,
}

impl MonteCarloProbabilityRecorder {
    pub fn open(path: impl AsRef<Path>) -> anyhow::Result<Self> {
        let path = path.as_ref().to_path_buf();
        initialize_csv(
            &path,
            MONTE_CARLO_PROBABILITY_CSV_HEADER,
            CsvHeaderPolicy::RotateTimestampedLegacyExtensionOnMismatch,
        )?;
        let delivered = load_contract_ids(&path)?;
        Ok(Self { path, delivered })
    }

    pub fn append(&mut self, row: &MonteCarloProbabilityCsvRow) -> anyhow::Result<bool> {
        if self.delivered.contains(&row.contract_id) {
            return Ok(false);
        }
        append_csv_row(
            &self.path,
            MONTE_CARLO_PROBABILITY_CSV_HEADER,
            &row.fields,
            CsvHeaderPolicy::RotateTimestampedLegacyExtensionOnMismatch,
        )?;
        self.delivered.insert(row.contract_id.clone());
        Ok(true)
    }
}

fn load_contract_ids(path: &Path) -> anyhow::Result<HashSet<String>> {
    let file = File::open(path)?;
    let mut lines = BufReader::new(file).lines();
    let Some(header) = lines.next().transpose()? else {
        return Ok(HashSet::new());
    };
    let headers = trading_infra::storage::csv::parse_line(&header);
    let Some(index) = headers.iter().position(|field| field == "contract_id") else {
        return Ok(HashSet::new());
    };
    let mut ids = HashSet::new();
    for line in lines {
        let fields = trading_infra::storage::csv::parse_line(&line?);
        if let Some(value) = fields.get(index).filter(|value| !value.is_empty()) {
            ids.insert(value.clone());
        }
    }
    Ok(ids)
}

const fn readiness(value: MonteCarloReadiness) -> &'static str {
    match value {
        MonteCarloReadiness::Ready => "READY",
        MonteCarloReadiness::NotReady => "NOT_READY",
    }
}

fn optional(value: Option<f64>) -> String {
    value.map(|value| value.to_string()).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use std::fs;

    use chrono::Utc;

    use crate::crowd_entry::monte_carlo::{MonteCarloEstimateV1, MonteCarloParameterSnapshotV1};

    use super::{MonteCarloProbabilityCsvRow, MonteCarloProbabilityRecorder};

    fn temp_csv(label: &str) -> std::path::PathBuf {
        std::env::temp_dir().join(format!(
            "crowd-entry-mc-{label}-{}-{}.csv",
            std::process::id(),
            Utc::now().timestamp_nanos_opt().unwrap_or_default()
        ))
    }

    fn estimate(seed: u64) -> MonteCarloEstimateV1 {
        MonteCarloEstimateV1::ready(
            seed,
            20_000,
            100.0,
            101.0,
            0.60,
            0.30,
            0.10,
            0.57,
            0.43,
            0.54,
            0.61,
            MonteCarloParameterSnapshotV1::default(),
        )
        .unwrap()
    }

    #[test]
    fn probability_recorder_is_idempotent_by_contract_across_restart() {
        let path = temp_csv("idempotent");
        let row = MonteCarloProbabilityCsvRow::new(
            "btc-10m:0:600000",
            "forecast-v3:0:600000",
            1_000,
            0,
            600_000,
            &estimate(7),
        )
        .unwrap();
        let mut recorder = MonteCarloProbabilityRecorder::open(&path).unwrap();

        assert!(recorder.append(&row).unwrap());
        drop(recorder);
        let mut recorder = MonteCarloProbabilityRecorder::open(&path).unwrap();
        assert!(!recorder.append(&row).unwrap());

        let contents = fs::read_to_string(&path).unwrap();
        assert_eq!(contents.lines().count(), 2);
        assert!(contents.contains("crowd_entry_order_flow_mc.v5"));
        assert!(contents.contains("impact_elasticity_bps"));
        assert!(contents.contains("recent_price_drift_bps_per_sec"));
        fs::remove_file(path).unwrap();
    }
}
