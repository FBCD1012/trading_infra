use std::{
    collections::HashSet,
    fs::File,
    io::{BufRead, BufReader},
    path::{Path, PathBuf},
};

use anyhow::ensure;

use crate::crowd_entry::{
    monte_carlo::{MONTE_CARLO_VERSION, MonteCarloEstimateV1, MonteCarloReadiness},
    path_monte_carlo::{CROWD_PATH_VERSION, CrowdPathAdvice, select_path_advice},
};
use trading_infra::storage::managed_csv::{CsvHeaderPolicy, append_csv_row, initialize_csv};

pub const CROWD_PATH_PROBABILITY_SCHEMA_VERSION: &str = "crowd_path_probability.v3";
pub const CROWD_PATH_PROBABILITY_CSV_HEADER: &str = "schema_version,contract_id,forecast_id,signal_ts_ms,window_start_ms,target_ts_ms,simulation_version,path_version,seed,path_count,primary_direction,entry_zone_lower,entry_zone_upper,adverse_zone_lower,adverse_zone_upper,p_entry_zone_touch,p_primary_activation,p_follow,p_absorb_reverse,p_sweep_reverse,p_direct_opposite,p_unresolved,p_follow_given_activation,p_absorb_reverse_given_activation,p_sweep_reverse_given_activation,p_direct_opposite_given_activation,p_reclaim_given_sweep,p_follow_relation,p_opposite_relation,p_flat_relation,p_unresolved_relation,p_direct_mechanism,p_absorption_mechanism,p_sweep_reclaim_mechanism,p_sweep_no_reclaim_mechanism,p_none_mechanism,p_follow_direct,p_follow_absorption,p_follow_sweep_reclaim,p_follow_sweep_no_reclaim,p_opposite_direct,p_opposite_absorption,p_opposite_sweep_reclaim,p_opposite_sweep_no_reclaim,p_flat_none,p_unresolved_none,p_follow_given_decisive_activation,p_opposite_given_decisive_activation,p_follow_direct_given_follow,p_follow_absorption_given_follow,p_follow_sweep_reclaim_given_follow,p_follow_sweep_no_reclaim_given_follow,p_opposite_direct_given_opposite,p_opposite_absorption_given_opposite,p_opposite_sweep_reclaim_given_opposite,p_opposite_sweep_no_reclaim_given_opposite,path_relation_explanation";

#[derive(Debug, Clone, PartialEq)]
pub struct CrowdPathProbabilityCsvRow {
    contract_id: String,
    fields: Vec<String>,
}

impl CrowdPathProbabilityCsvRow {
    #[allow(clippy::too_many_arguments)]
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
            "crowd path contract ID is empty"
        );
        ensure!(
            !forecast_id.trim().is_empty(),
            "crowd path forecast ID is empty"
        );
        ensure!(
            target_ts_ms > window_start_ms && signal_ts_ms >= window_start_ms,
            "invalid crowd path contract timestamps"
        );
        ensure!(
            estimate.version == MONTE_CARLO_VERSION,
            "unsupported Monte Carlo version"
        );
        ensure!(
            estimate.readiness == MonteCarloReadiness::Ready,
            "crowd path probability requires a ready estimate"
        );
        let path = estimate
            .crowd_path
            .as_ref()
            .ok_or_else(|| anyhow::anyhow!("ready estimate is missing crowd path probabilities"))?;
        ensure!(
            path.version == CROWD_PATH_VERSION,
            "unsupported crowd path version"
        );
        path.validate()?;
        let joint = path.joint_v2.as_ref().ok_or_else(|| {
            anyhow::anyhow!("v2 crowd path estimate is missing joint probabilities")
        })?;
        let path_relation = select_path_advice(path);
        Ok(Self {
            contract_id: contract_id.to_owned(),
            fields: vec![
                CROWD_PATH_PROBABILITY_SCHEMA_VERSION.to_owned(),
                contract_id.to_owned(),
                forecast_id.to_owned(),
                signal_ts_ms.to_string(),
                window_start_ms.to_string(),
                target_ts_ms.to_string(),
                estimate.version.clone(),
                path.version.clone(),
                estimate.seed.to_string(),
                path.path_count.to_string(),
                path.primary_direction.as_str().to_owned(),
                path.entry_zone.lower.to_string(),
                path.entry_zone.upper.to_string(),
                path.adverse_liquidity_zone.lower.to_string(),
                path.adverse_liquidity_zone.upper.to_string(),
                path.p_entry_zone_touch.to_string(),
                path.p_primary_activation.to_string(),
                path.p_follow.to_string(),
                path.p_absorb_reverse.to_string(),
                path.p_sweep_reverse.to_string(),
                path.p_direct_opposite.to_string(),
                path.p_unresolved.to_string(),
                optional(path.p_follow_given_activation),
                optional(path.p_absorb_reverse_given_activation),
                optional(path.p_sweep_reverse_given_activation),
                optional(path.p_direct_opposite_given_activation),
                optional(path.p_reclaim_given_sweep),
                joint.p_follow.to_string(),
                joint.p_opposite.to_string(),
                joint.p_flat.to_string(),
                joint.p_unresolved.to_string(),
                joint.p_direct.to_string(),
                joint.p_absorption.to_string(),
                joint.p_sweep_reclaim.to_string(),
                joint.p_sweep_no_reclaim.to_string(),
                joint.p_none.to_string(),
                joint.p_follow_direct.to_string(),
                joint.p_follow_absorption.to_string(),
                joint.p_follow_sweep_reclaim.to_string(),
                joint.p_follow_sweep_no_reclaim.to_string(),
                joint.p_opposite_direct.to_string(),
                joint.p_opposite_absorption.to_string(),
                joint.p_opposite_sweep_reclaim.to_string(),
                joint.p_opposite_sweep_no_reclaim.to_string(),
                joint.p_flat_none.to_string(),
                joint.p_unresolved_none.to_string(),
                optional(joint.p_follow_given_decisive_activation),
                optional(joint.p_opposite_given_decisive_activation),
                optional(joint.p_follow_direct_given_follow),
                optional(joint.p_follow_absorption_given_follow),
                optional(joint.p_follow_sweep_reclaim_given_follow),
                optional(joint.p_follow_sweep_no_reclaim_given_follow),
                optional(joint.p_opposite_direct_given_opposite),
                optional(joint.p_opposite_absorption_given_opposite),
                optional(joint.p_opposite_sweep_reclaim_given_opposite),
                optional(joint.p_opposite_sweep_no_reclaim_given_opposite),
                path_relation_label(path_relation).to_owned(),
            ],
        })
    }
}

#[derive(Debug)]
pub struct CrowdPathProbabilityRecorder {
    path: PathBuf,
    delivered: HashSet<String>,
}

impl CrowdPathProbabilityRecorder {
    pub fn open(path: impl AsRef<Path>) -> anyhow::Result<Self> {
        let path = path.as_ref().to_path_buf();
        initialize_csv(
            &path,
            CROWD_PATH_PROBABILITY_CSV_HEADER,
            CsvHeaderPolicy::RotateTimestampedLegacyExtensionOnMismatch,
        )?;
        let delivered = load_contract_ids(&path)?;
        Ok(Self { path, delivered })
    }

    pub fn append(&mut self, row: &CrowdPathProbabilityCsvRow) -> anyhow::Result<bool> {
        if self.delivered.contains(&row.contract_id) {
            return Ok(false);
        }
        append_csv_row(
            &self.path,
            CROWD_PATH_PROBABILITY_CSV_HEADER,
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

fn optional(value: Option<f64>) -> String {
    value.map(|value| value.to_string()).unwrap_or_default()
}

const fn path_relation_label(relation: CrowdPathAdvice) -> &'static str {
    match relation {
        CrowdPathAdvice::Follow => "FOLLOW",
        CrowdPathAdvice::AbsorbReverse => "ABSORB_REVERSE",
        CrowdPathAdvice::SweepReverse => "SWEEP_REVERSE",
        CrowdPathAdvice::Opposite => "OPPOSITE",
        CrowdPathAdvice::Observe => "OBSERVE",
    }
}

#[cfg(test)]
mod tests {
    use std::fs;

    use chrono::Utc;

    use crate::crowd_entry::{
        forecast::{ForecastDirection, ZoneBand},
        monte_carlo::{MonteCarloEstimateV1, MonteCarloParameterSnapshotV1},
        path_monte_carlo::{CrowdPathCounts, CrowdPathOutcome},
    };

    use super::{
        CROWD_PATH_PROBABILITY_CSV_HEADER, CrowdPathProbabilityCsvRow, CrowdPathProbabilityRecorder,
    };

    fn temp_csv(label: &str) -> std::path::PathBuf {
        std::env::temp_dir().join(format!(
            "crowd-path-probability-{label}-{}-{}.csv",
            std::process::id(),
            Utc::now().timestamp_nanos_opt().unwrap_or_default()
        ))
    }

    fn estimate() -> MonteCarloEstimateV1 {
        let mut estimate = MonteCarloEstimateV1::ready(
            7,
            20_000,
            100.0,
            100.1,
            0.70,
            0.20,
            0.10,
            0.60,
            0.40,
            0.55,
            0.65,
            MonteCarloParameterSnapshotV1::default(),
        )
        .unwrap();
        let mut counts = CrowdPathCounts::default();
        for _ in 0..6 {
            counts.record(CrowdPathOutcome::SweepReverse, true, true, true);
        }
        for _ in 0..2 {
            counts.record(CrowdPathOutcome::Follow, true, true, false);
        }
        counts.record(CrowdPathOutcome::DirectOpposite, true, true, false);
        counts.record(CrowdPathOutcome::Unresolved, false, false, false);
        estimate.crowd_path = Some(
            counts
                .into_estimate(
                    ForecastDirection::Long,
                    ZoneBand::normalized(100.0, 10.0).unwrap(),
                    ZoneBand::normalized(99.0, 10.0).unwrap(),
                )
                .unwrap(),
        );
        estimate
    }

    #[test]
    fn path_probability_recorder_has_stable_isolated_header_and_is_restart_idempotent() {
        let path = temp_csv("idempotent");
        let row = CrowdPathProbabilityCsvRow::new(
            "btc-10m:0:600000",
            "forecast-v3:0:600000",
            1_000,
            0,
            600_000,
            &estimate(),
        )
        .unwrap();
        let mut recorder = CrowdPathProbabilityRecorder::open(&path).unwrap();

        assert!(recorder.append(&row).unwrap());
        drop(recorder);
        let mut recorder = CrowdPathProbabilityRecorder::open(&path).unwrap();
        assert!(!recorder.append(&row).unwrap());

        let contents = fs::read_to_string(&path).unwrap();
        assert_eq!(
            contents.lines().next(),
            Some(CROWD_PATH_PROBABILITY_CSV_HEADER)
        );
        assert_eq!(contents.lines().count(), 2);
        assert!(contents.contains("crowd_entry_path_mc.v2"));
        assert!(contents.contains("SWEEP_REVERSE"));
        assert!(CROWD_PATH_PROBABILITY_CSV_HEADER.contains("p_entry_zone_touch"));
        assert!(CROWD_PATH_PROBABILITY_CSV_HEADER.contains("p_follow_sweep_reclaim"));
        assert!(CROWD_PATH_PROBABILITY_CSV_HEADER.contains("p_opposite_sweep_reclaim"));
        assert!(CROWD_PATH_PROBABILITY_CSV_HEADER.contains("p_follow_given_decisive_activation"));
        assert!(CROWD_PATH_PROBABILITY_CSV_HEADER.contains("path_relation_explanation"));
        assert!(!CROWD_PATH_PROBABILITY_CSV_HEADER.ends_with("advice"));
        assert!(!CROWD_PATH_PROBABILITY_CSV_HEADER.contains("p_crowd_long"));
        fs::remove_file(path).unwrap();
    }

    #[test]
    fn opening_v2_recorder_rotates_incompatible_v1_header() {
        let path = temp_csv("rotate-v1");
        let old_header = "schema_version,contract_id,forecast_id,signal_ts_ms,window_start_ms,target_ts_ms,simulation_version,path_version,seed,path_count,primary_direction,entry_zone_lower,entry_zone_upper,adverse_zone_lower,adverse_zone_upper,p_entry_zone_touch,p_primary_activation,p_follow,p_absorb_reverse,p_sweep_reverse,p_direct_opposite,p_unresolved,p_follow_given_activation,p_absorb_reverse_given_activation,p_sweep_reverse_given_activation,p_direct_opposite_given_activation,p_reclaim_given_sweep,advice";
        fs::write(&path, format!("{old_header}\nlegacy,row\n")).unwrap();

        let recorder = CrowdPathProbabilityRecorder::open(&path).unwrap();
        drop(recorder);

        let contents = fs::read_to_string(&path).unwrap();
        assert_eq!(
            contents.lines().next(),
            Some(CROWD_PATH_PROBABILITY_CSV_HEADER)
        );
        let stem = path.file_stem().unwrap().to_string_lossy();
        let legacy = fs::read_dir(path.parent().unwrap())
            .unwrap()
            .filter_map(Result::ok)
            .map(|entry| entry.path())
            .find(|candidate| {
                candidate.file_name().is_some_and(|name| {
                    let name = name.to_string_lossy();
                    name.starts_with(stem.as_ref()) && name.contains(".legacy.")
                })
            })
            .expect("v1 probability CSV should be rotated");
        assert!(fs::read_to_string(&legacy).unwrap().contains("legacy,row"));
        fs::remove_file(path).unwrap();
        fs::remove_file(legacy).unwrap();
    }
}
