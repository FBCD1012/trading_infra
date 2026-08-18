use std::{
    collections::HashSet,
    fs::File,
    io::{BufRead, BufReader},
    path::{Path, PathBuf},
};

use anyhow::ensure;

use crate::crowd_entry::advice::{ADVICE_VERSION, StructuralAdviceV1};
use trading_infra::storage::managed_csv::{CsvHeaderPolicy, append_csv_row, initialize_csv};

pub const ADVICE_CSV_HEADER: &str = "advice_version,forecast_id,zone_id,signal_ts_ms,target_ts_ms,crowd_direction,crowd_strength,price_response,depth_pressure_response,withdrawal_response,market_response,data_quality,structural_up_probability,structural_down_probability,calibrated,action,recommended_direction,reason_codes,missing_data_codes";

#[derive(Debug)]
pub struct AdviceRecorder {
    path: PathBuf,
    delivered: HashSet<String>,
}

impl AdviceRecorder {
    pub fn open(path: impl AsRef<Path>) -> anyhow::Result<Self> {
        let path = path.as_ref().to_path_buf();
        initialize_csv(
            &path,
            ADVICE_CSV_HEADER,
            CsvHeaderPolicy::RotateTimestampedLegacyExtensionOnMismatch,
        )?;
        let delivered = load_forecast_ids(&path)?;
        Ok(Self { path, delivered })
    }

    pub fn append(&mut self, advice: &StructuralAdviceV1) -> anyhow::Result<bool> {
        ensure!(
            advice.advice_version == ADVICE_VERSION,
            "unsupported crowd-entry advice version {}",
            advice.advice_version
        );
        if self.delivered.contains(&advice.forecast_id) {
            return Ok(false);
        }
        append_csv_row(
            &self.path,
            ADVICE_CSV_HEADER,
            &fields(advice),
            CsvHeaderPolicy::RotateTimestampedLegacyExtensionOnMismatch,
        )?;
        self.delivered.insert(advice.forecast_id.clone());
        Ok(true)
    }
}

fn fields(advice: &StructuralAdviceV1) -> Vec<String> {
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

fn load_forecast_ids(path: &Path) -> anyhow::Result<HashSet<String>> {
    let Ok(file) = File::open(path) else {
        return Ok(HashSet::new());
    };
    let mut lines = BufReader::new(file).lines();
    let Some(header) = lines.next().transpose()? else {
        return Ok(HashSet::new());
    };
    let headers = trading_infra::storage::csv::parse_line(&header);
    let Some(id_index) = headers.iter().position(|field| field == "forecast_id") else {
        return Ok(HashSet::new());
    };
    let mut ids = HashSet::new();
    for line in lines {
        let fields = trading_infra::storage::csv::parse_line(&line?);
        if let Some(id) = fields.get(id_index).filter(|id| !id.is_empty()) {
            ids.insert(id.clone());
        }
    }
    Ok(ids)
}

#[cfg(test)]
mod tests {
    use std::fs;

    use chrono::Utc;

    use crate::crowd_entry::{
        advice::{ADVICE_VERSION, AdviceAction, EventContractDirection, StructuralAdviceV1},
        advice_recorder::{ADVICE_CSV_HEADER, AdviceRecorder},
        forecast::ForecastDirection,
    };

    fn temp_csv(name: &str) -> std::path::PathBuf {
        std::env::temp_dir().join(format!(
            "crowd-entry-advice-{name}-{}-{}.csv",
            std::process::id(),
            Utc::now().timestamp_nanos_opt().unwrap_or_default()
        ))
    }

    fn advice(forecast_id: &str) -> StructuralAdviceV1 {
        StructuralAdviceV1 {
            advice_version: ADVICE_VERSION.to_owned(),
            forecast_id: forecast_id.to_owned(),
            zone_id: "1200000:round:11517:5000".to_owned(),
            signal_ts_ms: 1_500_000,
            target_ts_ms: 1_800_000,
            crowd_direction: ForecastDirection::Long,
            crowd_strength: 0.8125,
            price_response: 1.0,
            depth_pressure_response: 1.0,
            withdrawal_response: 1.0,
            market_response: 1.0,
            data_quality: 0.9,
            structural_up_probability: 0.719375,
            structural_down_probability: 0.280625,
            calibrated: false,
            action: AdviceAction::FollowUp,
            recommended_direction: Some(EventContractDirection::Up),
            reason_codes: vec![
                "price_up".to_owned(),
                "buy_depth_strengthening".to_owned(),
                "ask_liquidity_withdrawal".to_owned(),
            ],
            missing_data_codes: vec!["oi".to_owned()],
        }
    }

    #[test]
    fn opening_initializes_stable_advice_header() {
        let path = temp_csv("initialize");

        let _recorder = AdviceRecorder::open(&path).unwrap();

        assert_eq!(
            fs::read_to_string(&path).unwrap(),
            format!("{ADVICE_CSV_HEADER}\n")
        );
        fs::remove_file(path).unwrap();
    }

    #[test]
    fn append_persists_reproducible_formula_fields() {
        let path = temp_csv("fields");
        let mut recorder = AdviceRecorder::open(&path).unwrap();

        assert!(recorder.append(&advice("forecast-a")).unwrap());

        let contents = fs::read_to_string(&path).unwrap();
        assert!(contents.contains(ADVICE_VERSION));
        assert!(contents.contains("forecast-a"));
        assert!(contents.contains("0.8125"));
        assert!(contents.contains("0.719375"));
        assert!(contents.contains("follow_up"));
        assert!(contents.contains("price_up|buy_depth_strengthening|ask_liquidity_withdrawal"));
        assert!(contents.contains("oi"));
        fs::remove_file(path).unwrap();
    }

    #[test]
    fn advice_append_is_idempotent_across_restart() {
        let path = temp_csv("restart");
        let mut recorder = AdviceRecorder::open(&path).unwrap();
        let row = advice("forecast-a");
        assert!(recorder.append(&row).unwrap());
        drop(recorder);

        let mut reopened = AdviceRecorder::open(&path).unwrap();
        assert!(!reopened.append(&row).unwrap());

        assert_eq!(fs::read_to_string(&path).unwrap().lines().count(), 2);
        fs::remove_file(path).unwrap();
    }
}
