//! Read-only schemas for historical V5/V6 Dual Shadow artifacts.
//!
//! This module deliberately owns no state transition, writer, runtime controller,
//! or Settlement Kernel registration behavior.

use serde::{Deserialize, Serialize};

use crate::{
    crowd_entry::joint_path_model::JointPathCalibrationStateV1,
    liquidity::microstructure::DepthBehaviorSnapshotV1,
};

pub const DUAL_SHADOW_STATE_VERSION: &str = "crowd_entry_dual_shadow_state.v1";
pub const DUAL_SHADOW_RUNTIME_STATE_SCHEMA_VERSION: &str =
    "crowd_entry_dual_shadow_runtime_state.v1";
pub const DUAL_SHADOW_EVALUATION_SCHEMA_VERSION: &str = "crowd_entry_dual_shadow_evaluation.v1";
pub const DUAL_SHADOW_FIRST_READY_SCHEMA_VERSION: &str = "crowd_entry_dual_shadow_first_ready.v1";
pub const DUAL_SHADOW_COMPARISON_SCHEMA_VERSION: &str = "crowd_entry_dual_shadow_comparison.v1";
pub const DUAL_SHADOW_SETTLEMENT_SCHEMA_VERSION: &str = "crowd_entry_dual_shadow_settlement.v1";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ShadowModelKindV1 {
    V5,
    V6,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DualShadowOpportunityStatusV1 {
    Active,
    HandedOff,
    Expired,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DualShadowOpportunityV1 {
    pub opportunity_id: String,
    pub episode_id: String,
    pub symbol: String,
    pub opened_at_ms: i64,
    pub expires_at_ms: i64,
    pub trigger_price: f64,
    pub status: DualShadowOpportunityStatusV1,
    pub closed_at_ms: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ShadowProbabilityFreezeV1 {
    pub freeze_id: String,
    pub settlement_id: String,
    pub opportunity_id: String,
    pub model: ShadowModelKindV1,
    pub signal_ts_ms: i64,
    pub target_ts_ms: i64,
    pub trigger_price: f64,
    pub p_up: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ShadowComparisonFreezeV1 {
    pub comparison_id: String,
    pub settlement_id: String,
    pub opportunity_id: String,
    pub signal_ts_ms: i64,
    pub target_ts_ms: i64,
    pub trigger_price: f64,
    pub v5: ShadowProbabilityFreezeV1,
    pub v6: ShadowProbabilityFreezeV1,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DualShadowStateV1 {
    pub schema_version: String,
    pub opportunity: Option<DualShadowOpportunityV1>,
    pub v5_first_ready: Option<ShadowProbabilityFreezeV1>,
    pub v6_first_ready: Option<ShadowProbabilityFreezeV1>,
    pub comparison: Option<ShadowComparisonFreezeV1>,
}

impl Default for DualShadowStateV1 {
    fn default() -> Self {
        Self {
            schema_version: DUAL_SHADOW_STATE_VERSION.to_owned(),
            opportunity: None,
            v5_first_ready: None,
            v6_first_ready: None,
            comparison: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ArchivedDualShadowRuntimeStateV1 {
    pub schema_version: String,
    pub state: DualShadowStateV1,
}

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

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "freeze_kind", rename_all = "snake_case")]
pub enum CrowdEntryDualShadowSettlementPayloadV1 {
    FirstReady {
        freeze: ShadowProbabilityFreezeV1,
    },
    Comparison {
        comparison: ShadowComparisonFreezeV1,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CrowdEntryDualShadowSettlementResultV1 {
    pub schema_version: String,
    pub result_version: String,
    pub record: DualShadowSettlementRecordV1,
}

pub fn validate_runtime_state(archived: &ArchivedDualShadowRuntimeStateV1) -> anyhow::Result<()> {
    anyhow::ensure!(
        archived.schema_version == DUAL_SHADOW_RUNTIME_STATE_SCHEMA_VERSION,
        "unsupported Crowd Entry dual-shadow runtime state schema {}",
        archived.schema_version
    );
    anyhow::ensure!(
        archived.state.schema_version == DUAL_SHADOW_STATE_VERSION,
        "unsupported Crowd Entry dual-shadow state schema {}",
        archived.state.schema_version
    );
    Ok(())
}
