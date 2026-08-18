use std::{
    collections::HashSet,
    fs::File,
    io::{BufRead, BufReader},
    path::{Path, PathBuf},
};

use anyhow::ensure;
use serde::{Deserialize, Serialize};

use crate::crowd_entry::contract::{ContractCandidate, RegisteredContract};
use trading_infra::storage::managed_csv::{CsvHeaderPolicy, append_csv_row, initialize_csv};

pub const PATH_SCHEMA_VERSION: &str = "crowd_entry_path.v2";
pub const PATH_CSV_HEADER: &str = "schema_version,contract_id,forecast_id,observed_at_ms,role,zone_id,zone_lower,zone_upper,zone_sources,direction,p_crowd_long,p_crowd_short,p_crowd_inactive,probability_version,feature_snapshot_json";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PathRole {
    Primary,
    Resonance,
    Conflict,
}

impl PathRole {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Primary => "primary",
            Self::Resonance => "resonance",
            Self::Conflict => "conflict",
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct PathCsvRow {
    pub schema_version: String,
    pub contract_id: String,
    pub forecast_id: String,
    pub observed_at_ms: i64,
    pub role: PathRole,
    pub zone_id: String,
    pub zone_lower: f64,
    pub zone_upper: f64,
    pub zone_sources: String,
    pub direction: String,
    pub p_crowd_long: f64,
    pub p_crowd_short: f64,
    pub p_crowd_inactive: f64,
    pub probability_version: String,
    pub feature_snapshot_json: String,
}

impl PathCsvRow {
    pub fn from_candidate(
        contract: &RegisteredContract,
        candidate: &ContractCandidate,
        role: PathRole,
    ) -> anyhow::Result<Self> {
        Ok(Self {
            schema_version: PATH_SCHEMA_VERSION.to_owned(),
            contract_id: contract.contract_id.as_str().to_owned(),
            forecast_id: contract.forecast_id.as_str().to_owned(),
            observed_at_ms: candidate.features.observed_at_ms,
            role,
            zone_id: candidate.draft.zone_id.as_str().to_owned(),
            zone_lower: candidate.draft.zone.lower,
            zone_upper: candidate.draft.zone.upper,
            zone_sources: candidate
                .draft
                .sources
                .iter()
                .map(|source| source.as_str())
                .collect::<Vec<_>>()
                .join("|"),
            direction: candidate.draft.direction.as_str().to_owned(),
            p_crowd_long: candidate.draft.crowd_probabilities.p_long,
            p_crowd_short: candidate.draft.crowd_probabilities.p_short,
            p_crowd_inactive: candidate.draft.crowd_probabilities.p_inactive,
            probability_version: crate::crowd_entry::probability::CROWD_PROBABILITY_VERSION
                .to_owned(),
            feature_snapshot_json: serde_json::to_string(&candidate.features)?,
        })
    }

    fn material_key(&self) -> String {
        format!(
            "{}|{}|{}|{}|{}|{}|{}",
            self.contract_id,
            self.role.as_str(),
            self.zone_id,
            self.direction,
            self.p_crowd_long,
            self.p_crowd_short,
            self.probability_version
        )
    }

    fn fields(&self) -> Vec<String> {
        vec![
            self.schema_version.clone(),
            self.contract_id.clone(),
            self.forecast_id.clone(),
            self.observed_at_ms.to_string(),
            self.role.as_str().to_owned(),
            self.zone_id.clone(),
            self.zone_lower.to_string(),
            self.zone_upper.to_string(),
            self.zone_sources.clone(),
            self.direction.clone(),
            self.p_crowd_long.to_string(),
            self.p_crowd_short.to_string(),
            self.p_crowd_inactive.to_string(),
            self.probability_version.clone(),
            self.feature_snapshot_json.clone(),
        ]
    }
}

#[derive(Debug)]
pub struct PathRecorder {
    path: PathBuf,
    delivered: HashSet<String>,
}

impl PathRecorder {
    pub fn open(path: impl AsRef<Path>) -> anyhow::Result<Self> {
        let path = path.as_ref().to_path_buf();
        initialize_csv(
            &path,
            PATH_CSV_HEADER,
            CsvHeaderPolicy::RotateTimestampedLegacyExtensionOnMismatch,
        )?;
        let delivered = load_material_keys(&path)?;
        Ok(Self { path, delivered })
    }

    pub fn append(&mut self, row: &PathCsvRow) -> anyhow::Result<bool> {
        ensure!(
            row.schema_version == PATH_SCHEMA_VERSION,
            "unsupported crowd-entry path schema {}",
            row.schema_version
        );
        let key = row.material_key();
        if self.delivered.contains(&key) {
            return Ok(false);
        }
        append_csv_row(
            &self.path,
            PATH_CSV_HEADER,
            &row.fields(),
            CsvHeaderPolicy::RotateTimestampedLegacyExtensionOnMismatch,
        )?;
        self.delivered.insert(key);
        Ok(true)
    }
}

fn load_material_keys(path: &Path) -> anyhow::Result<HashSet<String>> {
    let Ok(file) = File::open(path) else {
        return Ok(HashSet::new());
    };
    let mut lines = BufReader::new(file).lines();
    let _ = lines.next().transpose()?;
    let mut keys = HashSet::new();
    for line in lines {
        let fields = trading_infra::storage::csv::parse_line(&line?);
        if fields.len() < 15 {
            continue;
        }
        keys.insert(format!(
            "{}|{}|{}|{}|{}|{}|{}",
            fields[1], fields[4], fields[5], fields[9], fields[10], fields[11], fields[13]
        ));
    }
    Ok(keys)
}

#[cfg(test)]
mod tests {
    use std::fs;

    use chrono::Utc;

    use super::{PATH_CSV_HEADER, PATH_SCHEMA_VERSION, PathCsvRow, PathRecorder, PathRole};

    fn temp_csv(name: &str) -> std::path::PathBuf {
        std::env::temp_dir().join(format!(
            "crowd-entry-path-{name}-{}-{}.csv",
            std::process::id(),
            Utc::now().timestamp_nanos_opt().unwrap_or_default()
        ))
    }

    fn row(role: PathRole, zone_id: &str) -> PathCsvRow {
        PathCsvRow {
            schema_version: PATH_SCHEMA_VERSION.to_owned(),
            contract_id: "btc-10m:1200000:1800000".to_owned(),
            forecast_id: "crowd-entry-contract-v2:1200000:1800000".to_owned(),
            observed_at_ms: 1_500_000,
            role,
            zone_id: zone_id.to_owned(),
            zone_lower: 99_950.0,
            zone_upper: 100_050.0,
            zone_sources: "round".to_owned(),
            direction: "long".to_owned(),
            p_crowd_long: 0.8,
            p_crowd_short: 0.1,
            p_crowd_inactive: 0.1,
            probability_version: "crowd_entry_probability.v1".to_owned(),
            feature_snapshot_json: r#"{"inside_zone":true}"#.to_owned(),
        }
    }

    #[test]
    fn path_rows_keep_primary_resonance_and_conflict_roles() {
        let path = temp_csv("roles");
        let mut recorder = PathRecorder::open(&path).unwrap();

        assert!(recorder.append(&row(PathRole::Primary, "primary")).unwrap());
        assert!(
            recorder
                .append(&row(PathRole::Resonance, "resonance"))
                .unwrap()
        );
        assert!(
            recorder
                .append(&row(PathRole::Conflict, "conflict"))
                .unwrap()
        );

        let contents = fs::read_to_string(&path).unwrap();
        assert_eq!(contents.lines().next().unwrap(), PATH_CSV_HEADER);
        assert!(contents.contains("primary"));
        assert!(contents.contains("resonance"));
        assert!(contents.contains("conflict"));
        fs::remove_file(path).unwrap();
    }

    #[test]
    fn duplicate_material_path_is_not_appended_after_restart() {
        let path = temp_csv("restart");
        let row = row(PathRole::Resonance, "resonance");
        let mut recorder = PathRecorder::open(&path).unwrap();
        assert!(recorder.append(&row).unwrap());
        drop(recorder);

        let mut reopened = PathRecorder::open(&path).unwrap();
        assert!(!reopened.append(&row).unwrap());
        assert_eq!(fs::read_to_string(&path).unwrap().lines().count(), 2);
        fs::remove_file(path).unwrap();
    }
}
