use serde::{Deserialize, Serialize};

use crate::{
    crowd_entry::{
        dual_shadow::{ShadowComparisonFreezeV1, ShadowModelKindV1, ShadowProbabilityFreezeV1},
        joint_path_model::JointPathCalibrationStateV1,
        recorder::CrowdEntryOutputLayout,
    },
    liquidity::microstructure::DepthBehaviorSnapshotV1,
};
use trading_infra::storage::managed_csv::{CsvHeaderPolicy, IdempotentCsvLedger};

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
    evaluations: IdempotentCsvLedger,
    first_ready: IdempotentCsvLedger,
    comparisons: IdempotentCsvLedger,
    settlements: IdempotentCsvLedger,
}

impl DualShadowRecorder {
    pub fn open(layout: &CrowdEntryOutputLayout) -> anyhow::Result<Self> {
        Ok(Self {
            evaluations: IdempotentCsvLedger::open(
                &layout.dual_shadow_evaluations_csv,
                EVALUATION_HEADER,
                CsvHeaderPolicy::RotateTimestampedLegacyExtensionOnMismatch,
                "evaluation_id",
            )?,
            first_ready: IdempotentCsvLedger::open(
                &layout.dual_shadow_first_ready_csv,
                FIRST_READY_HEADER,
                CsvHeaderPolicy::RotateTimestampedLegacyExtensionOnMismatch,
                "freeze_id",
            )?,
            comparisons: IdempotentCsvLedger::open(
                &layout.dual_shadow_comparisons_csv,
                COMPARISON_HEADER,
                CsvHeaderPolicy::RotateTimestampedLegacyExtensionOnMismatch,
                "comparison_id",
            )?,
            settlements: IdempotentCsvLedger::open(
                &layout.dual_shadow_settlements_csv,
                SETTLEMENT_HEADER,
                CsvHeaderPolicy::RotateTimestampedLegacyExtensionOnMismatch,
                "settlement_id",
            )?,
        })
    }

    pub fn append_evaluation(
        &mut self,
        record: &DualShadowEvaluationRecordV1,
    ) -> anyhow::Result<bool> {
        self.evaluations
            .append_if_new(&record.evaluation_id, &evaluation_fields(record)?)
    }

    pub fn append_first_ready(
        &mut self,
        freeze: &ShadowProbabilityFreezeV1,
    ) -> anyhow::Result<bool> {
        self.first_ready
            .append_if_new(&freeze.freeze_id, &first_ready_fields(freeze))
    }

    pub fn append_comparison(
        &mut self,
        comparison: &ShadowComparisonFreezeV1,
    ) -> anyhow::Result<bool> {
        self.comparisons
            .append_if_new(&comparison.comparison_id, &comparison_fields(comparison))
    }

    pub fn append_settlement(
        &mut self,
        settlement: &DualShadowSettlementRecordV1,
    ) -> anyhow::Result<bool> {
        self.settlements
            .append_if_new(&settlement.settlement_id, &settlement_fields(settlement))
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
