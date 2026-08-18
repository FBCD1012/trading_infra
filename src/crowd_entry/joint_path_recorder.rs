use std::{
    collections::HashSet,
    fs::File,
    io::{BufRead, BufReader},
    path::{Path, PathBuf},
};

use crate::crowd_entry::{
    joint_path_model::JointPathCalibrationStateV1,
    runtime_probability::{JointPathFrozenSignalV1, JointPathProbabilitySnapshotV1},
    settlement::CrowdEntryJointPathSettlementResultV1,
};
use trading_infra::storage::managed_csv::{CsvHeaderPolicy, append_csv_row, initialize_csv};

pub const JOINT_PATH_ESTIMATE_SCHEMA_VERSION: &str = "crowd_entry_joint_path_estimate.v2";
pub const JOINT_PATH_SETTLEMENT_SCHEMA_VERSION: &str = "crowd_entry_joint_path_settlement.v2";

pub const JOINT_PATH_ESTIMATE_CSV_HEADER: &str = "schema_version,record_type,protocol_version,signal_id,candidate_id,recommended_direction,signal_ts_ms,target_ts_ms,entry_price,artifact_id,artifact_cutoff_ms,oos_validation_state,raw_p_up,raw_p_down,calibrated_p_up,calibrated_p_down,seed,requested_paths,valid_paths,effective_neighbor_count,evaluation_latency_ms,crowd_path_json";
pub const JOINT_PATH_SETTLEMENT_CSV_HEADER: &str = "schema_version,result_version,settlement_id,protocol_version,signal_id,candidate_id,recommended_direction,signal_ts_ms,target_ts_ms,actual_ts_ms,lag_ms,timely,entry_price,settlement_price,actual_direction,prediction_correct,brier_score,artifact_id,artifact_cutoff_ms,oos_validation_state,raw_p_up,raw_p_down,calibrated_p_up,calibrated_p_down,seed,requested_paths,valid_paths,effective_neighbor_count,evaluation_latency_ms,crowd_path_json,price_protocol";

#[derive(Debug)]
pub struct JointPathRecorder {
    estimates_path: PathBuf,
    settlements_path: PathBuf,
    estimate_ids: HashSet<String>,
    settlement_ids: HashSet<String>,
}

impl JointPathRecorder {
    pub fn open(
        estimates_path: impl AsRef<Path>,
        settlements_path: impl AsRef<Path>,
    ) -> anyhow::Result<Self> {
        let estimates_path = estimates_path.as_ref().to_path_buf();
        let settlements_path = settlements_path.as_ref().to_path_buf();
        initialize_csv(
            &estimates_path,
            JOINT_PATH_ESTIMATE_CSV_HEADER,
            CsvHeaderPolicy::RotateTimestampedLegacyExtensionOnMismatch,
        )?;
        initialize_csv(
            &settlements_path,
            JOINT_PATH_SETTLEMENT_CSV_HEADER,
            CsvHeaderPolicy::RotateTimestampedLegacyExtensionOnMismatch,
        )?;
        Ok(Self {
            estimate_ids: load_ids(&estimates_path, "signal_id")?,
            settlement_ids: load_ids(&settlements_path, "settlement_id")?,
            estimates_path,
            settlements_path,
        })
    }

    pub fn append_frozen(&mut self, signal: &JointPathFrozenSignalV1) -> anyhow::Result<bool> {
        if self.estimate_ids.contains(&signal.signal_id) {
            return Ok(false);
        }
        append_csv_row(
            &self.estimates_path,
            JOINT_PATH_ESTIMATE_CSV_HEADER,
            &frozen_fields(signal)?,
            CsvHeaderPolicy::RotateTimestampedLegacyExtensionOnMismatch,
        )?;
        self.estimate_ids.insert(signal.signal_id.clone());
        Ok(true)
    }

    pub fn append_snapshot(
        &mut self,
        protocol_version: &str,
        candidate_id: &str,
        observed_at_ms: i64,
        entry_price: f64,
        oos_validation_state: JointPathCalibrationStateV1,
        record_type: &str,
        snapshot: &JointPathProbabilitySnapshotV1,
    ) -> anyhow::Result<bool> {
        let record_id =
            format!("crowd-entry-joint-path-{record_type}:{candidate_id}:{observed_at_ms}");
        if self.estimate_ids.contains(&record_id) {
            return Ok(false);
        }
        let calibrated = snapshot.calibrated_p_up.zip(snapshot.calibrated_p_down);
        let direction = calibrated
            .and_then(|(up, down)| {
                if up > down {
                    Some("UP")
                } else if down > up {
                    Some("DOWN")
                } else {
                    None
                }
            })
            .unwrap_or_default();
        append_csv_row(
            &self.estimates_path,
            JOINT_PATH_ESTIMATE_CSV_HEADER,
            &vec![
                JOINT_PATH_ESTIMATE_SCHEMA_VERSION.to_owned(),
                record_type.to_owned(),
                protocol_version.to_owned(),
                record_id.clone(),
                candidate_id.to_owned(),
                direction.to_owned(),
                observed_at_ms.to_string(),
                observed_at_ms.saturating_add(600_000).to_string(),
                entry_price.to_string(),
                snapshot.artifact_id.clone(),
                snapshot.artifact_cutoff_ms.to_string(),
                calibration_state(oos_validation_state).to_owned(),
                snapshot.raw_p_up.to_string(),
                snapshot.raw_p_down.to_string(),
                snapshot
                    .calibrated_p_up
                    .map(|value| value.to_string())
                    .unwrap_or_default(),
                snapshot
                    .calibrated_p_down
                    .map(|value| value.to_string())
                    .unwrap_or_default(),
                snapshot.seed.to_string(),
                snapshot.requested_paths.to_string(),
                snapshot.valid_paths.to_string(),
                snapshot.effective_neighbor_count.to_string(),
                snapshot.evaluation_latency_ms.to_string(),
                crowd_path_json(snapshot.crowd_path.as_ref())?,
            ],
            CsvHeaderPolicy::RotateTimestampedLegacyExtensionOnMismatch,
        )?;
        self.estimate_ids.insert(record_id);
        Ok(true)
    }

    pub fn append_settlement(
        &mut self,
        result: &CrowdEntryJointPathSettlementResultV1,
    ) -> anyhow::Result<bool> {
        if self.settlement_ids.contains(&result.settlement_id) {
            return Ok(false);
        }
        append_csv_row(
            &self.settlements_path,
            JOINT_PATH_SETTLEMENT_CSV_HEADER,
            &settlement_fields(result)?,
            CsvHeaderPolicy::RotateTimestampedLegacyExtensionOnMismatch,
        )?;
        self.settlement_ids.insert(result.settlement_id.clone());
        Ok(true)
    }
}

fn frozen_fields(signal: &JointPathFrozenSignalV1) -> anyhow::Result<Vec<String>> {
    Ok(vec![
        JOINT_PATH_ESTIMATE_SCHEMA_VERSION.to_owned(),
        "formal_frozen".to_owned(),
        signal.protocol_version.clone(),
        signal.signal_id.clone(),
        signal.candidate_id.clone(),
        signal.recommended_direction.as_str().to_ascii_uppercase(),
        signal.signal_ts_ms.to_string(),
        signal.target_ts_ms.to_string(),
        signal.entry_price.to_string(),
        signal.artifact_id.clone(),
        signal.artifact_cutoff_ms.to_string(),
        calibration_state(signal.oos_validation_state).to_owned(),
        signal.raw_p_up.to_string(),
        signal.raw_p_down.to_string(),
        signal.calibrated_p_up.to_string(),
        signal.calibrated_p_down.to_string(),
        signal.seed.to_string(),
        signal.requested_paths.to_string(),
        signal.valid_paths.to_string(),
        signal.effective_neighbor_count.to_string(),
        signal.evaluation_latency_ms.to_string(),
        crowd_path_json(signal.crowd_path.as_ref())?,
    ])
}

fn settlement_fields(
    result: &CrowdEntryJointPathSettlementResultV1,
) -> anyhow::Result<Vec<String>> {
    let signal = &result.signal;
    Ok(vec![
        result.schema_version.clone(),
        result.result_version.clone(),
        result.settlement_id.clone(),
        signal.protocol_version.clone(),
        signal.signal_id.clone(),
        signal.candidate_id.clone(),
        signal.recommended_direction.as_str().to_ascii_uppercase(),
        signal.signal_ts_ms.to_string(),
        signal.target_ts_ms.to_string(),
        result.actual_ts_ms.to_string(),
        result.lag_ms.to_string(),
        result.timely.to_string(),
        signal.entry_price.to_string(),
        result.settlement_price.to_string(),
        result
            .actual_direction
            .map(|direction| direction.as_str().to_ascii_uppercase())
            .unwrap_or_default(),
        result
            .prediction_correct
            .map(|value| value.to_string())
            .unwrap_or_default(),
        result
            .brier_score
            .map(|value| value.to_string())
            .unwrap_or_default(),
        signal.artifact_id.clone(),
        signal.artifact_cutoff_ms.to_string(),
        calibration_state(signal.oos_validation_state).to_owned(),
        signal.raw_p_up.to_string(),
        signal.raw_p_down.to_string(),
        signal.calibrated_p_up.to_string(),
        signal.calibrated_p_down.to_string(),
        signal.seed.to_string(),
        signal.requested_paths.to_string(),
        signal.valid_paths.to_string(),
        signal.effective_neighbor_count.to_string(),
        signal.evaluation_latency_ms.to_string(),
        crowd_path_json(signal.crowd_path.as_ref())?,
        result.price_protocol.clone(),
    ])
}

fn crowd_path_json(
    path: Option<&crate::crowd_entry::path_monte_carlo::CrowdPathEstimateV1>,
) -> anyhow::Result<String> {
    path.map(serde_json::to_string)
        .transpose()
        .map(|value| value.unwrap_or_default())
        .map_err(Into::into)
}

const fn calibration_state(state: JointPathCalibrationStateV1) -> &'static str {
    match state {
        JointPathCalibrationStateV1::Accepted => "accepted",
        JointPathCalibrationStateV1::Rejected => "rejected",
        JointPathCalibrationStateV1::InsufficientData => "insufficient_data",
    }
}

fn load_ids(path: &Path, id_field: &str) -> anyhow::Result<HashSet<String>> {
    let file = File::open(path)?;
    let mut lines = BufReader::new(file).lines();
    let Some(header) = lines.next().transpose()? else {
        return Ok(HashSet::new());
    };
    let headers = trading_infra::storage::csv::parse_line(&header);
    let Some(index) = headers.iter().position(|field| field == id_field) else {
        return Ok(HashSet::new());
    };
    let mut ids = HashSet::new();
    for line in lines {
        let fields = trading_infra::storage::csv::parse_line(&line?);
        if let Some(id) = fields.get(index).filter(|id| !id.is_empty()) {
            ids.insert(id.clone());
        }
    }
    Ok(ids)
}
