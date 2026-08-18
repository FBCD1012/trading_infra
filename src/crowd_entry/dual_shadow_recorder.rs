use std::{
    collections::HashSet,
    fs::File,
    io::{BufRead, BufReader},
    path::{Path, PathBuf},
};

use serde::{Deserialize, Serialize};

use crate::{
    crowd_entry::{
        dual_shadow::{ShadowComparisonFreezeV1, ShadowModelKindV1, ShadowProbabilityFreezeV1},
        joint_path_model::JointPathCalibrationStateV1,
        recorder::CrowdEntryOutputLayout,
    },
    liquidity::microstructure::DepthBehaviorSnapshotV1,
};
use trading_infra::storage::managed_csv::{CsvHeaderPolicy, append_csv_row, initialize_csv};

pub const DUAL_SHADOW_EVALUATION_SCHEMA_VERSION: &str = "crowd_entry_dual_shadow_evaluation.v1";
pub const DUAL_SHADOW_FIRST_READY_SCHEMA_VERSION: &str = "crowd_entry_dual_shadow_first_ready.v1";
pub const DUAL_SHADOW_COMPARISON_SCHEMA_VERSION: &str = "crowd_entry_dual_shadow_comparison.v1";
pub const DUAL_SHADOW_SETTLEMENT_SCHEMA_VERSION: &str = "crowd_entry_dual_shadow_settlement.v1";

const EVALUATION_HEADER: &str = "schema_version,evaluation_id,opportunity_id,episode_id,model,observed_at_ms,readiness,blockers_json,artifact_id,artifact_state,raw_p_up,calibrated_p_up,evaluation_latency_ms,session,volatility_bucket,data_quality,depth_behavior_json";
const FIRST_READY_HEADER: &str = "schema_version,freeze_id,settlement_id,opportunity_id,model,signal_ts_ms,target_ts_ms,trigger_price,p_up";
const COMPARISON_HEADER: &str = "schema_version,comparison_id,settlement_id,opportunity_id,signal_ts_ms,target_ts_ms,trigger_price,v5_freeze_id,v5_p_up,v6_freeze_id,v6_p_up";
const SETTLEMENT_HEADER: &str = "schema_version,settlement_id,opportunity_id,freeze_kind,signal_ts_ms,target_ts_ms,actual_ts_ms,lag_ms,timely,trigger_price,settlement_price,actual_up,v5_p_up,v6_p_up,v5_brier,v6_brier,price_protocol";

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DualShadowEvaluationRecordV1 {
    pub evaluation_id: String,
    pub opportunity_id: String,
    pub episode_id: String,
    pub model: ShadowModelKindV1,
    pub observed_at_ms: i64,
    pub readiness: String,
    pub blockers: Vec<String>,
    pub artifact_id: Option<String>,
    pub artifact_state: Option<JointPathCalibrationStateV1>,
    pub raw_p_up: Option<f64>,
    pub calibrated_p_up: Option<f64>,
    pub evaluation_latency_ms: u64,
    pub session: String,
    pub volatility_bucket: String,
    pub data_quality: f64,
    pub depth_behavior: Option<DepthBehaviorSnapshotV1>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DualShadowSettlementRecordV1 {
    pub settlement_id: String,
    pub opportunity_id: String,
    pub freeze_kind: String,
    pub signal_ts_ms: i64,
    pub target_ts_ms: i64,
    pub actual_ts_ms: i64,
    pub lag_ms: i64,
    pub timely: bool,
    pub trigger_price: f64,
    pub settlement_price: f64,
    pub actual_up: Option<bool>,
    pub v5_p_up: Option<f64>,
    pub v6_p_up: Option<f64>,
    pub v5_brier: Option<f64>,
    pub v6_brier: Option<f64>,
    pub price_protocol: String,
}

#[derive(Debug)]
pub struct DualShadowRecorder {
    evaluations_path: PathBuf,
    first_ready_path: PathBuf,
    comparisons_path: PathBuf,
    settlements_path: PathBuf,
    evaluation_ids: HashSet<String>,
    first_ready_ids: HashSet<String>,
    comparison_ids: HashSet<String>,
    settlement_ids: HashSet<String>,
}

impl DualShadowRecorder {
    pub fn open(layout: &CrowdEntryOutputLayout) -> anyhow::Result<Self> {
        for (path, header) in [
            (&layout.dual_shadow_evaluations_csv, EVALUATION_HEADER),
            (&layout.dual_shadow_first_ready_csv, FIRST_READY_HEADER),
            (&layout.dual_shadow_comparisons_csv, COMPARISON_HEADER),
            (&layout.dual_shadow_settlements_csv, SETTLEMENT_HEADER),
        ] {
            initialize_csv(
                path,
                header,
                CsvHeaderPolicy::RotateTimestampedLegacyExtensionOnMismatch,
            )?;
        }
        Ok(Self {
            evaluation_ids: load_ids(&layout.dual_shadow_evaluations_csv, "evaluation_id")?,
            first_ready_ids: load_ids(&layout.dual_shadow_first_ready_csv, "freeze_id")?,
            comparison_ids: load_ids(&layout.dual_shadow_comparisons_csv, "comparison_id")?,
            settlement_ids: load_ids(&layout.dual_shadow_settlements_csv, "settlement_id")?,
            evaluations_path: layout.dual_shadow_evaluations_csv.clone(),
            first_ready_path: layout.dual_shadow_first_ready_csv.clone(),
            comparisons_path: layout.dual_shadow_comparisons_csv.clone(),
            settlements_path: layout.dual_shadow_settlements_csv.clone(),
        })
    }

    pub fn append_evaluation(
        &mut self,
        record: &DualShadowEvaluationRecordV1,
    ) -> anyhow::Result<bool> {
        if self.evaluation_ids.contains(&record.evaluation_id) {
            return Ok(false);
        }
        append_csv_row(
            &self.evaluations_path,
            EVALUATION_HEADER,
            &evaluation_fields(record)?,
            CsvHeaderPolicy::RotateTimestampedLegacyExtensionOnMismatch,
        )?;
        self.evaluation_ids.insert(record.evaluation_id.clone());
        Ok(true)
    }

    pub fn append_first_ready(
        &mut self,
        freeze: &ShadowProbabilityFreezeV1,
    ) -> anyhow::Result<bool> {
        if self.first_ready_ids.contains(&freeze.freeze_id) {
            return Ok(false);
        }
        append_csv_row(
            &self.first_ready_path,
            FIRST_READY_HEADER,
            &first_ready_fields(freeze),
            CsvHeaderPolicy::RotateTimestampedLegacyExtensionOnMismatch,
        )?;
        self.first_ready_ids.insert(freeze.freeze_id.clone());
        Ok(true)
    }

    pub fn append_comparison(
        &mut self,
        comparison: &ShadowComparisonFreezeV1,
    ) -> anyhow::Result<bool> {
        if self.comparison_ids.contains(&comparison.comparison_id) {
            return Ok(false);
        }
        append_csv_row(
            &self.comparisons_path,
            COMPARISON_HEADER,
            &comparison_fields(comparison),
            CsvHeaderPolicy::RotateTimestampedLegacyExtensionOnMismatch,
        )?;
        self.comparison_ids.insert(comparison.comparison_id.clone());
        Ok(true)
    }

    pub fn append_settlement(
        &mut self,
        settlement: &DualShadowSettlementRecordV1,
    ) -> anyhow::Result<bool> {
        if self.settlement_ids.contains(&settlement.settlement_id) {
            return Ok(false);
        }
        append_csv_row(
            &self.settlements_path,
            SETTLEMENT_HEADER,
            &settlement_fields(settlement),
            CsvHeaderPolicy::RotateTimestampedLegacyExtensionOnMismatch,
        )?;
        self.settlement_ids.insert(settlement.settlement_id.clone());
        Ok(true)
    }
}

fn evaluation_fields(record: &DualShadowEvaluationRecordV1) -> anyhow::Result<Vec<String>> {
    Ok(vec![
        DUAL_SHADOW_EVALUATION_SCHEMA_VERSION.to_owned(),
        record.evaluation_id.clone(),
        record.opportunity_id.clone(),
        record.episode_id.clone(),
        model_name(record.model).to_owned(),
        record.observed_at_ms.to_string(),
        record.readiness.clone(),
        serde_json::to_string(&record.blockers)?,
        record.artifact_id.clone().unwrap_or_default(),
        record
            .artifact_state
            .map(calibration_state)
            .unwrap_or_default()
            .to_owned(),
        optional(record.raw_p_up),
        optional(record.calibrated_p_up),
        record.evaluation_latency_ms.to_string(),
        record.session.clone(),
        record.volatility_bucket.clone(),
        record.data_quality.to_string(),
        record
            .depth_behavior
            .as_ref()
            .map(serde_json::to_string)
            .transpose()?
            .unwrap_or_default(),
    ])
}

fn first_ready_fields(freeze: &ShadowProbabilityFreezeV1) -> Vec<String> {
    vec![
        DUAL_SHADOW_FIRST_READY_SCHEMA_VERSION.to_owned(),
        freeze.freeze_id.clone(),
        freeze.settlement_id.clone(),
        freeze.opportunity_id.clone(),
        model_name(freeze.model).to_owned(),
        freeze.signal_ts_ms.to_string(),
        freeze.target_ts_ms.to_string(),
        freeze.trigger_price.to_string(),
        freeze.p_up.to_string(),
    ]
}

fn comparison_fields(comparison: &ShadowComparisonFreezeV1) -> Vec<String> {
    vec![
        DUAL_SHADOW_COMPARISON_SCHEMA_VERSION.to_owned(),
        comparison.comparison_id.clone(),
        comparison.settlement_id.clone(),
        comparison.opportunity_id.clone(),
        comparison.signal_ts_ms.to_string(),
        comparison.target_ts_ms.to_string(),
        comparison.trigger_price.to_string(),
        comparison.v5.freeze_id.clone(),
        comparison.v5.p_up.to_string(),
        comparison.v6.freeze_id.clone(),
        comparison.v6.p_up.to_string(),
    ]
}

fn settlement_fields(settlement: &DualShadowSettlementRecordV1) -> Vec<String> {
    vec![
        DUAL_SHADOW_SETTLEMENT_SCHEMA_VERSION.to_owned(),
        settlement.settlement_id.clone(),
        settlement.opportunity_id.clone(),
        settlement.freeze_kind.clone(),
        settlement.signal_ts_ms.to_string(),
        settlement.target_ts_ms.to_string(),
        settlement.actual_ts_ms.to_string(),
        settlement.lag_ms.to_string(),
        settlement.timely.to_string(),
        settlement.trigger_price.to_string(),
        settlement.settlement_price.to_string(),
        settlement
            .actual_up
            .map(|value| value.to_string())
            .unwrap_or_default(),
        optional(settlement.v5_p_up),
        optional(settlement.v6_p_up),
        optional(settlement.v5_brier),
        optional(settlement.v6_brier),
        settlement.price_protocol.clone(),
    ]
}

const fn model_name(model: ShadowModelKindV1) -> &'static str {
    match model {
        ShadowModelKindV1::V5 => "v5",
        ShadowModelKindV1::V6 => "v6",
    }
}

const fn calibration_state(state: JointPathCalibrationStateV1) -> &'static str {
    match state {
        JointPathCalibrationStateV1::Accepted => "accepted",
        JointPathCalibrationStateV1::Rejected => "rejected",
        JointPathCalibrationStateV1::InsufficientData => "insufficient_data",
    }
}

fn optional(value: Option<f64>) -> String {
    value.map(|value| value.to_string()).unwrap_or_default()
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
