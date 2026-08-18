use std::{
    collections::HashSet,
    fs::File,
    io::{BufRead, BufReader},
    path::{Path, PathBuf},
};

use anyhow::{Context, ensure};
use serde::{Deserialize, Serialize};

use crate::{
    config::{Config, SettlementLane},
    crowd_entry::{
        advice::{EventContractDirection, StructuralAdviceV1},
        calibration::FinalProbabilityEstimateV1,
        contract::{ContractId, RegisteredContract},
        dual_shadow::{
            DUAL_SHADOW_HORIZON_MS, ShadowComparisonFreezeV1, ShadowModelKindV1,
            ShadowProbabilityFreezeV1,
        },
        dual_shadow_recorder::{
            DUAL_SHADOW_SETTLEMENT_SCHEMA_VERSION, DualShadowRecorder, DualShadowSettlementRecordV1,
        },
        forecast::{ForecastDirection, RegisteredForecast, window_start_ms, window_target_ms},
        horizon::{SIGNAL_RELATIVE_HORIZON_PROTOCOL, SignalHorizonV1},
        joint_path::JOINT_PATH_PROTOCOL_VERSION,
        joint_path_model::JointPathCalibrationStateV1,
        joint_path_recorder::{JOINT_PATH_SETTLEMENT_SCHEMA_VERSION, JointPathRecorder},
        monte_carlo::MonteCarloEstimateV1,
        path_monte_carlo::{PathMechanism, SettlementRelation},
        recorder::{CrowdEntryOutputLayout, normalize_path},
        runtime_probability::JointPathFrozenSignalV1,
    },
    event_contract::{
        EventContractPayoff, EventOutcome, SETTLEMENT_PRICE_PROTOCOL, directional_outcome,
        up_contract_outcome,
    },
    settlement::{
        AdapterRegistry, DeliveryReceipt, Registration, SettlementAdapter,
        SettlementDispatchReport, SettlementDispatcher, SettlementEvidence, SettlementId,
        SettlementKernel, SettlementTaskDraft, SettlementTrade, SqliteSettlementStore,
        StoredSettlementResult, StoredSettlementTask,
    },
    storage::csv_writer::{CsvHeaderPolicy, append_csv_row, initialize_csv},
    types::MarketDirection,
};

mod legacy_resolution;
mod resolution;
mod task_drafts;

pub use legacy_resolution::*;
pub use resolution::*;
pub use task_drafts::*;

pub const ADAPTER_VERSION: &str = "crowd_entry_forecast_adapter.v1";
pub const LEGACY_PAYLOAD_VERSION: &str = "crowd_entry_forecast_payload.v1";
pub const PAYLOAD_VERSION: &str = "crowd_entry_forecast_payload.v2";
pub const RESULT_VERSION: &str = "crowd_entry_forecast_result.v2";
pub const SETTLEMENT_SCHEMA_VERSION: &str = "crowd_entry_settlement.v1";
pub const ADVICE_SETTLEMENT_SCHEMA_VERSION: &str = "crowd_entry_advice_settlement.v1";
pub const INTENT_OBSERVATION_PROTOCOL: &str = "first-post-boundary-agg-trade-side.v1";
pub const CONTRACT_ADAPTER_VERSION: &str = "crowd_entry_contract_adapter.v2";
pub const CONTRACT_PAYLOAD_VERSION: &str = "crowd_entry_contract_payload.v2";
pub const CONTRACT_RESULT_VERSION: &str = "crowd_entry_contract_result.v2";
pub const CONTRACT_SETTLEMENT_SCHEMA_VERSION: &str = "crowd_entry_contract_settlement.v2";
pub const CONTRACT_ADVICE_SETTLEMENT_SCHEMA_VERSION: &str =
    "crowd_entry_contract_advice_settlement.v2";
pub const MONTE_CARLO_ADAPTER_VERSION: &str = "crowd_entry_monte_carlo_adapter.v4";
pub const LEGACY_MONTE_CARLO_PAYLOAD_VERSION: &str = "crowd_entry_monte_carlo_payload.v2";
pub const MONTE_CARLO_PAYLOAD_VERSION: &str = "crowd_entry_monte_carlo_payload.v3";
pub const MONTE_CARLO_RESULT_VERSION: &str = "crowd_entry_monte_carlo_result.v3";
pub const MONTE_CARLO_SETTLEMENT_SCHEMA_VERSION: &str = "crowd_entry_monte_carlo_settlement.v1";
pub const CROWD_PATH_SETTLEMENT_SCHEMA_VERSION: &str = "crowd_path_settlement.v2";
pub const JOINT_PATH_ADAPTER_VERSION: &str = "crowd_entry_joint_path_adapter.v1";
pub const JOINT_PATH_PAYLOAD_VERSION: &str = "crowd_entry_joint_path_payload.v1";
pub const JOINT_PATH_RESULT_VERSION: &str = "crowd_entry_joint_path_result.v1";
pub const DUAL_SHADOW_ADAPTER_VERSION: &str = "crowd_entry_dual_shadow_adapter.v1";
pub const DUAL_SHADOW_PAYLOAD_VERSION: &str = "crowd_entry_dual_shadow_payload.v1";
pub const DUAL_SHADOW_RESULT_VERSION: &str = "crowd_entry_dual_shadow_result.v1";

const SETTLEMENT_CSV_HEADER: &str = "schema_version,result_version,settlement_id,forecast_id,direction,signal_ts_ms,window_start_ms,target_ts_ms,actual_ts_ms,lag_ms,timely,outcome,entry_price,settlement_price,intent_observation_protocol,observed_aggressive_direction,intent_prediction_correct,event_direction,follow_result_r,fade_result_r,mfe_bps,mae_bps,price_protocol";
pub const ADVICE_SETTLEMENT_CSV_HEADER: &str = "schema_version,advice_version,settlement_id,forecast_id,signal_ts_ms,target_ts_ms,actual_ts_ms,lag_ms,timely,action,recommended_direction,structural_up_probability,structural_down_probability,calibrated,event_direction,advice_correct,up_probability_squared_error,entry_price,settlement_price,price_protocol";
pub const CONTRACT_SETTLEMENT_CSV_HEADER: &str = "schema_version,result_version,settlement_id,contract_id,forecast_id,primary_zone_id,resonance_zone_ids,initial_conflict_zone_ids,direction,signal_ts_ms,window_start_ms,target_ts_ms,actual_ts_ms,lag_ms,timely,outcome,entry_price,settlement_price,intent_observation_protocol,observed_aggressive_direction,intent_prediction_correct,event_direction,follow_result_r,fade_result_r,mfe_bps,mae_bps,price_protocol";
pub const CONTRACT_ADVICE_SETTLEMENT_CSV_HEADER: &str = "schema_version,advice_version,settlement_id,contract_id,forecast_id,primary_zone_id,resonance_zone_ids,initial_conflict_zone_ids,signal_ts_ms,target_ts_ms,actual_ts_ms,lag_ms,timely,action,recommended_direction,structural_up_probability,structural_down_probability,calibrated,event_direction,advice_correct,up_probability_squared_error,entry_price,settlement_price,price_protocol";
pub const MONTE_CARLO_SETTLEMENT_CSV_HEADER: &str = "schema_version,result_version,settlement_id,contract_id,forecast_id,signal_ts_ms,window_start_ms,target_ts_ms,actual_ts_ms,lag_ms,timely,window_open_price,signal_price,settlement_price,event_direction,simulation_version,seed,path_count,p_up,p_down,p_up_ci_low,p_up_ci_high,up_probability_squared_error,parameter_snapshot_json,price_protocol";
pub const CROWD_PATH_SETTLEMENT_CSV_HEADER: &str = "schema_version,result_version,settlement_id,contract_id,forecast_id,signal_ts_ms,window_start_ms,target_ts_ms,actual_ts_ms,lag_ms,timely,path_version,primary_direction,entry_zone_lower,entry_zone_upper,adverse_zone_lower,adverse_zone_upper,p_entry_zone_touch,p_primary_activation,p_follow_given_activation,p_absorb_reverse_given_activation,p_sweep_reverse_given_activation,p_direct_opposite_given_activation,p_reclaim_given_sweep,p_follow_relation,p_opposite_relation,p_flat_relation,p_unresolved_relation,p_direct_mechanism,p_absorption_mechanism,p_sweep_reclaim_mechanism,p_sweep_no_reclaim_mechanism,p_none_mechanism,p_follow_direct,p_follow_absorption,p_follow_sweep_reclaim,p_follow_sweep_no_reclaim,p_opposite_direct,p_opposite_absorption,p_opposite_sweep_reclaim,p_opposite_sweep_no_reclaim,p_flat_none,p_unresolved_none,p_follow_given_decisive_activation,p_opposite_given_decisive_activation,p_follow_direct_given_follow,p_follow_absorption_given_follow,p_follow_sweep_reclaim_given_follow,p_follow_sweep_no_reclaim_given_follow,p_opposite_direct_given_opposite,p_opposite_absorption_given_opposite,p_opposite_sweep_reclaim_given_opposite,p_opposite_sweep_no_reclaim_given_opposite,actual_entry_zone_touched,actual_adverse_zone_touched,reclaimed_by_settlement,terminal_relation,actual_settlement_relation,actual_path_mechanism,event_direction,window_open_price,settlement_price,price_protocol";

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CrowdEntrySettlementPayload {
    pub forecast_id: String,
    pub direction: ForecastDirection,
    pub signal_ts_ms: i64,
    pub window_start_ms: i64,
    pub target_ts_ms: i64,
    pub entry_price: f64,
    pub p_crowd_long: f64,
    pub p_crowd_short: f64,
    pub p_crowd_inactive: f64,
    #[serde(default)]
    pub advice: Option<StructuralAdviceV1>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CrowdEntrySettlementResult {
    pub schema_version: String,
    pub result_version: String,
    pub settlement_id: String,
    pub forecast_id: String,
    pub direction: ForecastDirection,
    pub signal_ts_ms: i64,
    pub window_start_ms: i64,
    pub target_ts_ms: i64,
    pub actual_ts_ms: i64,
    pub lag_ms: i64,
    pub timely: bool,
    pub outcome: String,
    pub entry_price: f64,
    pub settlement_price: f64,
    pub intent_observation_protocol: String,
    pub observed_aggressive_direction: Option<ForecastDirection>,
    pub intent_prediction_correct: Option<bool>,
    pub event_direction: Option<String>,
    pub follow_result_r: Option<f64>,
    pub fade_result_r: Option<f64>,
    pub mfe_bps: Option<f64>,
    pub mae_bps: Option<f64>,
    pub price_protocol: String,
    #[serde(default)]
    pub advice: Option<StructuralAdviceV1>,
    #[serde(default)]
    pub advice_correct: Option<bool>,
    #[serde(default)]
    pub up_probability_squared_error: Option<f64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CrowdEntryContractSettlementPayload {
    pub contract_id: String,
    pub forecast_id: String,
    pub direction: ForecastDirection,
    pub signal_ts_ms: i64,
    pub window_start_ms: i64,
    pub target_ts_ms: i64,
    pub entry_price: f64,
    pub p_crowd_long: f64,
    pub p_crowd_short: f64,
    pub p_crowd_inactive: f64,
    pub primary_zone_id: String,
    pub resonance_zone_ids: Vec<String>,
    pub initial_conflict_zone_ids: Vec<String>,
    pub advice: StructuralAdviceV1,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CrowdEntryContractSettlementResult {
    pub contract_id: String,
    pub primary_zone_id: String,
    pub resonance_zone_ids: Vec<String>,
    pub initial_conflict_zone_ids: Vec<String>,
    #[serde(flatten)]
    pub base: CrowdEntrySettlementResult,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CrowdEntryMonteCarloSettlementPayload {
    pub horizon_protocol: String,
    pub contract_id: String,
    pub forecast_id: String,
    pub signal_ts_ms: i64,
    pub window_start_ms: i64,
    pub target_ts_ms: i64,
    pub window_open_price: f64,
    pub signal_price: f64,
    pub monte_carlo: MonteCarloEstimateV1,
    #[serde(default)]
    pub final_probability: Option<FinalProbabilityEstimateV1>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CrowdEntryMonteCarloSettlementResult {
    pub schema_version: String,
    pub result_version: String,
    pub settlement_id: String,
    pub contract_id: String,
    pub forecast_id: String,
    pub signal_ts_ms: i64,
    pub window_start_ms: i64,
    pub target_ts_ms: i64,
    pub actual_ts_ms: i64,
    pub lag_ms: i64,
    pub timely: bool,
    pub window_open_price: f64,
    pub signal_price: f64,
    pub settlement_price: f64,
    pub event_direction: Option<String>,
    pub up_probability_squared_error: Option<f64>,
    pub price_protocol: String,
    pub monte_carlo: MonteCarloEstimateV1,
    #[serde(default)]
    pub final_probability: Option<FinalProbabilityEstimateV1>,
    #[serde(default)]
    pub crowd_path_observation: Option<CrowdPathSettlementObservationV1>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CrowdEntryJointPathSettlementPayloadV1 {
    pub signal: JointPathFrozenSignalV1,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CrowdEntryJointPathSettlementResultV1 {
    pub schema_version: String,
    pub result_version: String,
    pub settlement_id: String,
    pub signal: JointPathFrozenSignalV1,
    pub actual_ts_ms: i64,
    pub lag_ms: i64,
    pub timely: bool,
    pub settlement_price: f64,
    pub actual_direction: Option<EventContractDirection>,
    pub prediction_correct: Option<bool>,
    pub brier_score: Option<f64>,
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

impl CrowdEntryDualShadowSettlementPayloadV1 {
    pub fn comparison(&self) -> Option<&ShadowComparisonFreezeV1> {
        match self {
            Self::FirstReady { .. } => None,
            Self::Comparison { comparison } => Some(comparison),
        }
    }

    fn settlement_key(&self) -> &str {
        match self {
            Self::FirstReady { freeze } => &freeze.settlement_id,
            Self::Comparison { comparison } => &comparison.settlement_id,
        }
    }

    fn settlement_values(&self) -> (&str, &str, i64, i64, f64, Option<f64>, Option<f64>) {
        match self {
            Self::FirstReady { freeze } => {
                let (v5_p_up, v6_p_up) = match freeze.model {
                    ShadowModelKindV1::V5 => (Some(freeze.p_up), None),
                    ShadowModelKindV1::V6 => (None, Some(freeze.p_up)),
                };
                (
                    &freeze.opportunity_id,
                    match freeze.model {
                        ShadowModelKindV1::V5 => "v5_first_ready",
                        ShadowModelKindV1::V6 => "v6_first_ready",
                    },
                    freeze.signal_ts_ms,
                    freeze.target_ts_ms,
                    freeze.trigger_price,
                    v5_p_up,
                    v6_p_up,
                )
            }
            Self::Comparison { comparison } => (
                &comparison.opportunity_id,
                "comparison",
                comparison.signal_ts_ms,
                comparison.target_ts_ms,
                comparison.trigger_price,
                Some(comparison.v5.p_up),
                Some(comparison.v6.p_up),
            ),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CrowdEntryDualShadowSettlementResultV1 {
    pub schema_version: String,
    pub result_version: String,
    pub record: DualShadowSettlementRecordV1,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CrowdPathSettlementObservationV1 {
    pub entry_zone_touched: bool,
    pub adverse_zone_touched: bool,
    pub reclaimed_by_settlement: bool,
    pub terminal_relation: String,
    #[serde(default)]
    pub settlement_relation: Option<SettlementRelation>,
    #[serde(default)]
    pub path_mechanism: Option<PathMechanism>,
}

struct CrowdEntrySettlementAdapter {
    settlements_csv: PathBuf,
    delivered: HashSet<String>,
    advice_settlements_csv: PathBuf,
    advice_delivered: HashSet<String>,
}

impl CrowdEntrySettlementAdapter {
    fn open(
        settlements_csv: impl AsRef<Path>,
        advice_settlements_csv: impl AsRef<Path>,
    ) -> anyhow::Result<Self> {
        let settlements_csv = settlements_csv.as_ref().to_path_buf();
        let advice_settlements_csv = advice_settlements_csv.as_ref().to_path_buf();
        initialize_csv(
            &settlements_csv,
            SETTLEMENT_CSV_HEADER,
            CsvHeaderPolicy::RotateTimestampedLegacyExtensionOnMismatch,
        )?;
        let delivered = load_settlement_ids(&settlements_csv)?;
        initialize_csv(
            &advice_settlements_csv,
            ADVICE_SETTLEMENT_CSV_HEADER,
            CsvHeaderPolicy::RotateTimestampedLegacyExtensionOnMismatch,
        )?;
        let advice_delivered = load_settlement_ids(&advice_settlements_csv)?;
        Ok(Self {
            settlements_csv,
            delivered,
            advice_settlements_csv,
            advice_delivered,
        })
    }
}

impl SettlementAdapter for CrowdEntrySettlementAdapter {
    fn lane(&self) -> SettlementLane {
        SettlementLane::CrowdEntryForecast
    }

    fn adapter_version(&self) -> &'static str {
        ADAPTER_VERSION
    }

    fn result_version(&self) -> &'static str {
        RESULT_VERSION
    }

    fn resolve(
        &self,
        task: &StoredSettlementTask,
        evidence: &SettlementEvidence,
    ) -> anyhow::Result<serde_json::Value> {
        ensure!(
            matches!(
                task.payload_version.as_str(),
                PAYLOAD_VERSION | LEGACY_PAYLOAD_VERSION
            ),
            "unsupported crowd-entry settlement payload version {}",
            task.payload_version
        );
        let payload: CrowdEntrySettlementPayload =
            serde_json::from_value(task.payload_json.clone())
                .context("invalid crowd-entry settlement payload")?;
        Ok(serde_json::to_value(resolve_crowd_entry_payload(
            &payload, evidence,
        )?)?)
    }

    fn deliver(&mut self, result: &StoredSettlementResult) -> anyhow::Result<DeliveryReceipt> {
        let row: CrowdEntrySettlementResult = serde_json::from_value(result.result_json.clone())
            .context("invalid crowd-entry settlement result")?;
        let base_already_present = self.delivered.contains(&row.settlement_id);
        let advice_already_present =
            row.advice.is_none() || self.advice_delivered.contains(&row.settlement_id);
        if !base_already_present {
            append_csv_row(
                &self.settlements_csv,
                SETTLEMENT_CSV_HEADER,
                &settlement_fields(&row),
                CsvHeaderPolicy::RotateTimestampedLegacyExtensionOnMismatch,
            )?;
            self.delivered.insert(row.settlement_id.clone());
        }
        if row.advice.is_some() && !advice_already_present {
            append_csv_row(
                &self.advice_settlements_csv,
                ADVICE_SETTLEMENT_CSV_HEADER,
                &advice_settlement_fields(&row),
                CsvHeaderPolicy::RotateTimestampedLegacyExtensionOnMismatch,
            )?;
            self.advice_delivered.insert(row.settlement_id.clone());
        }
        Ok(DeliveryReceipt {
            already_present: base_already_present && advice_already_present,
            notification: None,
        })
    }
}

pub struct CrowdEntrySettlementRuntime {
    kernel: SettlementKernel,
    dispatcher: SettlementDispatcher,
}

impl std::fmt::Debug for CrowdEntrySettlementRuntime {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("CrowdEntrySettlementRuntime")
    }
}

impl CrowdEntrySettlementRuntime {
    pub fn open(
        database_path: impl AsRef<Path>,
        settlements_csv: impl AsRef<Path>,
        advice_settlements_csv: impl AsRef<Path>,
        config: &Config,
    ) -> anyhow::Result<Self> {
        let database_path = database_path.as_ref();
        ensure!(
            normalize_path(database_path)?
                != normalize_path(Path::new(&config.settlement.database_path))?,
            "crowd-entry settlement database overlaps configured settlement database"
        );
        let adapter = CrowdEntrySettlementAdapter::open(settlements_csv, advice_settlements_csv)?;
        let kernel = SettlementKernel::new(SqliteSettlementStore::open(
            database_path,
            config.settlement.busy_timeout_ms,
        )?);
        let mut registry = AdapterRegistry::new();
        registry.register(Box::new(adapter))?;
        let dispatcher = SettlementDispatcher::new(
            SqliteSettlementStore::open(database_path, config.settlement.busy_timeout_ms)?,
            registry,
            config.settlement.delivery_retry_base_ms,
            config.settlement.delivery_retry_max_ms,
        );
        Ok(Self { kernel, dispatcher })
    }

    pub fn register(
        &mut self,
        registered: &RegisteredForecast,
        advice: Option<&StructuralAdviceV1>,
        now_ms: i64,
        max_lag_ms: i64,
    ) -> anyhow::Result<Registration> {
        self.kernel
            .register(&task_draft(registered, advice, max_lag_ms)?, now_ms)
    }

    pub fn observe_trades(
        &mut self,
        trades: impl IntoIterator<Item = SettlementTrade>,
    ) -> anyhow::Result<Vec<SettlementEvidence>> {
        self.kernel.observe_trades(trades)
    }

    pub fn dispatch_due(&mut self, now_ms: i64) -> anyhow::Result<SettlementDispatchReport> {
        self.dispatcher.dispatch_due_report(now_ms)
    }
}

struct CrowdEntryMonteCarloSettlementAdapter {
    settlements_csv: PathBuf,
    delivered: HashSet<String>,
    crowd_path_settlements_csv: PathBuf,
    crowd_path_delivered: HashSet<String>,
}

struct CrowdEntryJointPathSettlementAdapter {
    recorder: JointPathRecorder,
}

struct CrowdEntryDualShadowSettlementAdapter {
    recorder: DualShadowRecorder,
}

impl CrowdEntryJointPathSettlementAdapter {
    fn open(
        estimates_csv: impl AsRef<Path>,
        settlements_csv: impl AsRef<Path>,
    ) -> anyhow::Result<Self> {
        Ok(Self {
            recorder: JointPathRecorder::open(estimates_csv, settlements_csv)?,
        })
    }
}

impl SettlementAdapter for CrowdEntryJointPathSettlementAdapter {
    fn lane(&self) -> SettlementLane {
        SettlementLane::CrowdEntryForecast
    }

    fn adapter_version(&self) -> &'static str {
        JOINT_PATH_ADAPTER_VERSION
    }

    fn result_version(&self) -> &'static str {
        JOINT_PATH_RESULT_VERSION
    }

    fn resolve(
        &self,
        task: &StoredSettlementTask,
        evidence: &SettlementEvidence,
    ) -> anyhow::Result<serde_json::Value> {
        ensure!(
            task.payload_version == JOINT_PATH_PAYLOAD_VERSION,
            "unsupported Crowd Entry joint-path payload version {}",
            task.payload_version
        );
        let payload: CrowdEntryJointPathSettlementPayloadV1 =
            serde_json::from_value(task.payload_json.clone())
                .context("invalid Crowd Entry joint-path settlement payload")?;
        Ok(serde_json::to_value(
            resolve_crowd_entry_joint_path_payload(&payload, evidence)?,
        )?)
    }

    fn deliver(&mut self, result: &StoredSettlementResult) -> anyhow::Result<DeliveryReceipt> {
        let row: CrowdEntryJointPathSettlementResultV1 =
            serde_json::from_value(result.result_json.clone())
                .context("invalid Crowd Entry joint-path settlement result")?;
        let appended = self.recorder.append_settlement(&row)?;
        Ok(DeliveryReceipt {
            already_present: !appended,
            notification: None,
        })
    }
}

impl CrowdEntryDualShadowSettlementAdapter {
    fn open(layout: &CrowdEntryOutputLayout) -> anyhow::Result<Self> {
        Ok(Self {
            recorder: DualShadowRecorder::open(layout)?,
        })
    }
}

impl SettlementAdapter for CrowdEntryDualShadowSettlementAdapter {
    fn lane(&self) -> SettlementLane {
        SettlementLane::CrowdEntryForecast
    }

    fn adapter_version(&self) -> &'static str {
        DUAL_SHADOW_ADAPTER_VERSION
    }

    fn result_version(&self) -> &'static str {
        DUAL_SHADOW_RESULT_VERSION
    }

    fn resolve(
        &self,
        task: &StoredSettlementTask,
        evidence: &SettlementEvidence,
    ) -> anyhow::Result<serde_json::Value> {
        ensure!(
            task.payload_version == DUAL_SHADOW_PAYLOAD_VERSION,
            "unsupported Crowd Entry dual-shadow payload version {}",
            task.payload_version
        );
        let payload: CrowdEntryDualShadowSettlementPayloadV1 =
            serde_json::from_value(task.payload_json.clone())
                .context("invalid Crowd Entry dual-shadow settlement payload")?;
        Ok(serde_json::to_value(
            resolve_crowd_entry_dual_shadow_payload(&payload, evidence)?,
        )?)
    }

    fn deliver(&mut self, result: &StoredSettlementResult) -> anyhow::Result<DeliveryReceipt> {
        let result: CrowdEntryDualShadowSettlementResultV1 =
            serde_json::from_value(result.result_json.clone())
                .context("invalid Crowd Entry dual-shadow settlement result")?;
        ensure!(
            result.schema_version == DUAL_SHADOW_SETTLEMENT_SCHEMA_VERSION
                && result.result_version == DUAL_SHADOW_RESULT_VERSION,
            "unsupported Crowd Entry dual-shadow settlement result"
        );
        let appended = self.recorder.append_settlement(&result.record)?;
        Ok(DeliveryReceipt {
            already_present: !appended,
            notification: None,
        })
    }
}

impl CrowdEntryMonteCarloSettlementAdapter {
    fn open(
        settlements_csv: impl AsRef<Path>,
        crowd_path_settlements_csv: impl AsRef<Path>,
    ) -> anyhow::Result<Self> {
        let settlements_csv = settlements_csv.as_ref().to_path_buf();
        let crowd_path_settlements_csv = crowd_path_settlements_csv.as_ref().to_path_buf();
        initialize_csv(
            &settlements_csv,
            MONTE_CARLO_SETTLEMENT_CSV_HEADER,
            CsvHeaderPolicy::RotateTimestampedLegacyExtensionOnMismatch,
        )?;
        let delivered = load_settlement_ids(&settlements_csv)?;
        initialize_csv(
            &crowd_path_settlements_csv,
            CROWD_PATH_SETTLEMENT_CSV_HEADER,
            CsvHeaderPolicy::RotateTimestampedLegacyExtensionOnMismatch,
        )?;
        let crowd_path_delivered = load_settlement_ids(&crowd_path_settlements_csv)?;
        Ok(Self {
            settlements_csv,
            delivered,
            crowd_path_settlements_csv,
            crowd_path_delivered,
        })
    }
}

impl SettlementAdapter for CrowdEntryMonteCarloSettlementAdapter {
    fn lane(&self) -> SettlementLane {
        SettlementLane::CrowdEntryForecast
    }

    fn adapter_version(&self) -> &'static str {
        MONTE_CARLO_ADAPTER_VERSION
    }

    fn result_version(&self) -> &'static str {
        MONTE_CARLO_RESULT_VERSION
    }

    fn resolve(
        &self,
        task: &StoredSettlementTask,
        evidence: &SettlementEvidence,
    ) -> anyhow::Result<serde_json::Value> {
        ensure!(
            task.payload_version == MONTE_CARLO_PAYLOAD_VERSION
                || task.payload_version == LEGACY_MONTE_CARLO_PAYLOAD_VERSION,
            "unsupported Crowd Entry Monte Carlo payload version {}",
            task.payload_version
        );
        let payload: CrowdEntryMonteCarloSettlementPayload =
            serde_json::from_value(task.payload_json.clone())
                .context("invalid Crowd Entry Monte Carlo settlement payload")?;
        Ok(serde_json::to_value(
            resolve_crowd_entry_monte_carlo_payload(&payload, evidence)?,
        )?)
    }

    fn deliver(&mut self, result: &StoredSettlementResult) -> anyhow::Result<DeliveryReceipt> {
        let row: CrowdEntryMonteCarloSettlementResult =
            serde_json::from_value(result.result_json.clone())
                .context("invalid Crowd Entry Monte Carlo settlement result")?;
        let already_present = self.delivered.contains(&row.settlement_id);
        if !already_present {
            append_csv_row(
                &self.settlements_csv,
                MONTE_CARLO_SETTLEMENT_CSV_HEADER,
                &monte_carlo_settlement_fields(&row),
                CsvHeaderPolicy::RotateTimestampedLegacyExtensionOnMismatch,
            )?;
            self.delivered.insert(row.settlement_id.clone());
        }
        let path_expected =
            row.monte_carlo.crowd_path.is_some() && row.crowd_path_observation.is_some();
        let path_already_present =
            !path_expected || self.crowd_path_delivered.contains(&row.settlement_id);
        if path_expected && !path_already_present {
            append_csv_row(
                &self.crowd_path_settlements_csv,
                CROWD_PATH_SETTLEMENT_CSV_HEADER,
                &crowd_path_settlement_fields(&row)?,
                CsvHeaderPolicy::RotateTimestampedLegacyExtensionOnMismatch,
            )?;
            self.crowd_path_delivered.insert(row.settlement_id.clone());
        }
        Ok(DeliveryReceipt {
            already_present: already_present && path_already_present,
            notification: None,
        })
    }
}

pub struct CrowdEntryMonteCarloSettlementRuntime {
    kernel: SettlementKernel,
    dispatcher: SettlementDispatcher,
}

impl std::fmt::Debug for CrowdEntryMonteCarloSettlementRuntime {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("CrowdEntryMonteCarloSettlementRuntime")
    }
}

impl CrowdEntryMonteCarloSettlementRuntime {
    pub fn open(
        database_path: impl AsRef<Path>,
        settlements_csv: impl AsRef<Path>,
        crowd_path_settlements_csv: impl AsRef<Path>,
        config: &Config,
    ) -> anyhow::Result<Self> {
        Self::open_internal(
            database_path,
            settlements_csv,
            crowd_path_settlements_csv,
            None,
            None,
            config,
        )
    }

    pub fn open_with_joint_path(
        database_path: impl AsRef<Path>,
        settlements_csv: impl AsRef<Path>,
        crowd_path_settlements_csv: impl AsRef<Path>,
        joint_path_estimates_csv: impl AsRef<Path>,
        joint_path_settlements_csv: impl AsRef<Path>,
        config: &Config,
    ) -> anyhow::Result<Self> {
        Self::open_internal(
            database_path,
            settlements_csv,
            crowd_path_settlements_csv,
            Some((
                joint_path_estimates_csv.as_ref().to_path_buf(),
                joint_path_settlements_csv.as_ref().to_path_buf(),
            )),
            None,
            config,
        )
    }

    pub fn open_with_dual_shadow(
        database_path: impl AsRef<Path>,
        settlements_csv: impl AsRef<Path>,
        crowd_path_settlements_csv: impl AsRef<Path>,
        dual_shadow_layout: &CrowdEntryOutputLayout,
        config: &Config,
    ) -> anyhow::Result<Self> {
        Self::open_internal(
            database_path,
            settlements_csv,
            crowd_path_settlements_csv,
            None,
            Some(dual_shadow_layout.clone()),
            config,
        )
    }

    pub fn open_with_joint_path_and_dual_shadow(
        database_path: impl AsRef<Path>,
        settlements_csv: impl AsRef<Path>,
        crowd_path_settlements_csv: impl AsRef<Path>,
        joint_path_estimates_csv: impl AsRef<Path>,
        joint_path_settlements_csv: impl AsRef<Path>,
        dual_shadow_layout: &CrowdEntryOutputLayout,
        config: &Config,
    ) -> anyhow::Result<Self> {
        Self::open_internal(
            database_path,
            settlements_csv,
            crowd_path_settlements_csv,
            Some((
                joint_path_estimates_csv.as_ref().to_path_buf(),
                joint_path_settlements_csv.as_ref().to_path_buf(),
            )),
            Some(dual_shadow_layout.clone()),
            config,
        )
    }

    fn open_internal(
        database_path: impl AsRef<Path>,
        settlements_csv: impl AsRef<Path>,
        crowd_path_settlements_csv: impl AsRef<Path>,
        joint_path_paths: Option<(PathBuf, PathBuf)>,
        dual_shadow_layout: Option<CrowdEntryOutputLayout>,
        config: &Config,
    ) -> anyhow::Result<Self> {
        let database_path = database_path.as_ref();
        ensure!(
            normalize_path(database_path)?
                != normalize_path(Path::new(&config.settlement.database_path))?,
            "Crowd Entry Monte Carlo database overlaps configured settlement database"
        );
        let adapter = CrowdEntryMonteCarloSettlementAdapter::open(
            settlements_csv,
            crowd_path_settlements_csv,
        )?;
        let kernel = SettlementKernel::new(SqliteSettlementStore::open(
            database_path,
            config.settlement.busy_timeout_ms,
        )?);
        let mut registry = AdapterRegistry::new();
        registry.register(Box::new(adapter))?;
        if let Some((estimates_csv, settlements_csv)) = joint_path_paths {
            registry.register(Box::new(CrowdEntryJointPathSettlementAdapter::open(
                estimates_csv,
                settlements_csv,
            )?))?;
        }
        if let Some(layout) = dual_shadow_layout.as_ref() {
            registry.register(Box::new(CrowdEntryDualShadowSettlementAdapter::open(
                layout,
            )?))?;
        }
        let dispatcher = SettlementDispatcher::new(
            SqliteSettlementStore::open(database_path, config.settlement.busy_timeout_ms)?,
            registry,
            config.settlement.delivery_retry_base_ms,
            config.settlement.delivery_retry_max_ms,
        );
        Ok(Self { kernel, dispatcher })
    }

    pub fn register(
        &mut self,
        registered: &RegisteredContract,
        now_ms: i64,
        max_lag_ms: i64,
    ) -> anyhow::Result<Registration> {
        self.kernel
            .register(&monte_carlo_task_draft(registered, max_lag_ms)?, now_ms)
    }

    pub fn register_with_probability(
        &mut self,
        registered: &RegisteredContract,
        final_probability: &FinalProbabilityEstimateV1,
        now_ms: i64,
        max_lag_ms: i64,
    ) -> anyhow::Result<Registration> {
        self.kernel.register(
            &monte_carlo_task_draft_with_probability(
                registered,
                Some(final_probability),
                max_lag_ms,
            )?,
            now_ms,
        )
    }

    pub fn register_joint_path(
        &mut self,
        signal: &JointPathFrozenSignalV1,
        now_ms: i64,
        max_lag_ms: i64,
    ) -> anyhow::Result<Registration> {
        self.kernel
            .register(&joint_path_task_draft(signal, max_lag_ms)?, now_ms)
    }

    pub fn register_dual_shadow_first_ready(
        &mut self,
        freeze: &ShadowProbabilityFreezeV1,
        now_ms: i64,
        max_lag_ms: i64,
    ) -> anyhow::Result<Registration> {
        self.kernel.register(
            &dual_shadow_first_ready_task_draft(freeze, max_lag_ms)?,
            now_ms,
        )
    }

    pub fn register_dual_shadow_comparison(
        &mut self,
        comparison: &ShadowComparisonFreezeV1,
        now_ms: i64,
        max_lag_ms: i64,
    ) -> anyhow::Result<Registration> {
        self.kernel.register(
            &dual_shadow_comparison_task_draft(comparison, max_lag_ms)?,
            now_ms,
        )
    }

    pub fn observe_trades(
        &mut self,
        trades: impl IntoIterator<Item = SettlementTrade>,
    ) -> anyhow::Result<Vec<SettlementEvidence>> {
        self.kernel.observe_trades(trades)
    }

    pub fn dispatch_due(&mut self, now_ms: i64) -> anyhow::Result<SettlementDispatchReport> {
        self.dispatcher.dispatch_due_report(now_ms)
    }

    pub fn pending_payloads(&self) -> anyhow::Result<Vec<CrowdEntryMonteCarloSettlementPayload>> {
        self.kernel
            .store()
            .nonterminal_tasks()?
            .into_iter()
            .filter(|task| {
                task.payload_version == MONTE_CARLO_PAYLOAD_VERSION
                    || task.payload_version == LEGACY_MONTE_CARLO_PAYLOAD_VERSION
            })
            .map(|task| {
                ensure!(
                    task.lane == SettlementLane::CrowdEntryForecast,
                    "pending Monte Carlo task is outside the Crowd Entry lane"
                );
                ensure!(
                    task.adapter_version == MONTE_CARLO_ADAPTER_VERSION,
                    "pending Monte Carlo task adapter changed"
                );
                let payload: CrowdEntryMonteCarloSettlementPayload =
                    serde_json::from_value(task.payload_json.clone())
                        .context("invalid pending Crowd Entry Monte Carlo payload")?;
                let expected_id =
                    SettlementId::new(SettlementLane::CrowdEntryForecast, &payload.contract_id)?;
                ensure!(
                    task.settlement_id == expected_id,
                    "pending Crowd Entry Monte Carlo settlement identity changed"
                );
                ensure!(
                    task.target_ts_ms == payload.target_ts_ms,
                    "pending Crowd Entry Monte Carlo target changed"
                );
                validate_signal_relative_payload(&payload)?;
                Ok(payload)
            })
            .collect()
    }

    pub fn pending_joint_path_signals(&self) -> anyhow::Result<Vec<JointPathFrozenSignalV1>> {
        self.kernel
            .store()
            .nonterminal_tasks()?
            .into_iter()
            .filter(|task| task.payload_version == JOINT_PATH_PAYLOAD_VERSION)
            .map(|task| {
                ensure!(
                    task.lane == SettlementLane::CrowdEntryForecast
                        && task.adapter_version == JOINT_PATH_ADAPTER_VERSION,
                    "pending joint-path task identity changed"
                );
                let payload: CrowdEntryJointPathSettlementPayloadV1 =
                    serde_json::from_value(task.payload_json)
                        .context("invalid pending Crowd Entry joint-path payload")?;
                ensure!(
                    task.target_ts_ms == payload.signal.target_ts_ms,
                    "pending Crowd Entry joint-path target changed"
                );
                Ok(payload.signal)
            })
            .collect()
    }

    pub fn acknowledged_result(
        &self,
        contract_id: &ContractId,
    ) -> anyhow::Result<Option<StoredSettlementResult>> {
        let settlement_id =
            SettlementId::new(SettlementLane::CrowdEntryForecast, contract_id.as_str())?;
        Ok(self
            .dispatcher
            .store()
            .result(&settlement_id)?
            .filter(|result| result.acknowledged_at_ms.is_some()))
    }

    pub fn acknowledged_joint_path_result(
        &self,
        signal_id: &str,
    ) -> anyhow::Result<Option<StoredSettlementResult>> {
        let settlement_id = SettlementId::new(SettlementLane::CrowdEntryForecast, signal_id)?;
        Ok(self
            .dispatcher
            .store()
            .result(&settlement_id)?
            .filter(|result| {
                result.acknowledged_at_ms.is_some()
                    && result.result_version == JOINT_PATH_RESULT_VERSION
            }))
    }
}

fn monte_carlo_settlement_fields(row: &CrowdEntryMonteCarloSettlementResult) -> Vec<String> {
    vec![
        row.schema_version.clone(),
        row.result_version.clone(),
        row.settlement_id.clone(),
        row.contract_id.clone(),
        row.forecast_id.clone(),
        row.signal_ts_ms.to_string(),
        row.window_start_ms.to_string(),
        row.target_ts_ms.to_string(),
        row.actual_ts_ms.to_string(),
        row.lag_ms.to_string(),
        row.timely.to_string(),
        row.window_open_price.to_string(),
        row.signal_price.to_string(),
        row.settlement_price.to_string(),
        row.event_direction.clone().unwrap_or_default(),
        row.monte_carlo.version.clone(),
        row.monte_carlo.seed.to_string(),
        row.monte_carlo.path_count.to_string(),
        optional_f64(row.monte_carlo.p_up),
        optional_f64(row.monte_carlo.p_down),
        optional_f64(row.monte_carlo.p_up_ci_low),
        optional_f64(row.monte_carlo.p_up_ci_high),
        optional_f64(row.up_probability_squared_error),
        serde_json::to_string(&row.monte_carlo.parameter_snapshot)
            .expect("Monte Carlo parameter snapshot is serializable"),
        row.price_protocol.clone(),
    ]
}

fn crowd_path_settlement_fields(
    row: &CrowdEntryMonteCarloSettlementResult,
) -> anyhow::Result<Vec<String>> {
    let path = row
        .monte_carlo
        .crowd_path
        .as_ref()
        .context("crowd path settlement is missing frozen probabilities")?;
    let observed = row
        .crowd_path_observation
        .as_ref()
        .context("crowd path settlement is missing observed path")?;
    let mut fields = vec![
        CROWD_PATH_SETTLEMENT_SCHEMA_VERSION.to_owned(),
        row.result_version.clone(),
        row.settlement_id.clone(),
        row.contract_id.clone(),
        row.forecast_id.clone(),
        row.signal_ts_ms.to_string(),
        row.window_start_ms.to_string(),
        row.target_ts_ms.to_string(),
        row.actual_ts_ms.to_string(),
        row.lag_ms.to_string(),
        row.timely.to_string(),
        path.version.clone(),
        path.primary_direction.as_str().to_owned(),
        path.entry_zone.lower.to_string(),
        path.entry_zone.upper.to_string(),
        path.adverse_liquidity_zone.lower.to_string(),
        path.adverse_liquidity_zone.upper.to_string(),
        path.p_entry_zone_touch.to_string(),
        path.p_primary_activation.to_string(),
        optional_f64(path.p_follow_given_activation),
        optional_f64(path.p_absorb_reverse_given_activation),
        optional_f64(path.p_sweep_reverse_given_activation),
        optional_f64(path.p_direct_opposite_given_activation),
        optional_f64(path.p_reclaim_given_sweep),
    ];
    if let Some(joint) = &path.joint_v2 {
        fields.extend([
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
            optional_f64(joint.p_follow_given_decisive_activation),
            optional_f64(joint.p_opposite_given_decisive_activation),
            optional_f64(joint.p_follow_direct_given_follow),
            optional_f64(joint.p_follow_absorption_given_follow),
            optional_f64(joint.p_follow_sweep_reclaim_given_follow),
            optional_f64(joint.p_follow_sweep_no_reclaim_given_follow),
            optional_f64(joint.p_opposite_direct_given_opposite),
            optional_f64(joint.p_opposite_absorption_given_opposite),
            optional_f64(joint.p_opposite_sweep_reclaim_given_opposite),
            optional_f64(joint.p_opposite_sweep_no_reclaim_given_opposite),
        ]);
    } else {
        fields.extend(std::iter::repeat_n(String::new(), 29));
    }
    fields.extend([
        observed.entry_zone_touched.to_string(),
        observed.adverse_zone_touched.to_string(),
        observed.reclaimed_by_settlement.to_string(),
        observed.terminal_relation.clone(),
        observed
            .settlement_relation
            .map(settlement_relation_label)
            .unwrap_or_default()
            .to_owned(),
        observed
            .path_mechanism
            .map(path_mechanism_label)
            .unwrap_or_default()
            .to_owned(),
        row.event_direction.clone().unwrap_or_default(),
        row.window_open_price.to_string(),
        row.settlement_price.to_string(),
        row.price_protocol.clone(),
    ]);
    Ok(fields)
}

const fn settlement_relation_label(relation: SettlementRelation) -> &'static str {
    match relation {
        SettlementRelation::Follow => "FOLLOW",
        SettlementRelation::Opposite => "OPPOSITE",
        SettlementRelation::Flat => "FLAT",
        SettlementRelation::Unresolved => "UNRESOLVED",
    }
}

const fn path_mechanism_label(mechanism: PathMechanism) -> &'static str {
    match mechanism {
        PathMechanism::Direct => "DIRECT",
        PathMechanism::LiquiditySweepReclaim => "LIQUIDITY_SWEEP_RECLAIM",
        PathMechanism::LiquiditySweepNoReclaim => "LIQUIDITY_SWEEP_NO_RECLAIM",
        PathMechanism::Absorption => "ABSORPTION",
        PathMechanism::None => "NONE",
    }
}

struct CrowdEntryContractSettlementAdapter {
    settlements_csv: PathBuf,
    delivered: HashSet<String>,
    advice_settlements_csv: PathBuf,
    advice_delivered: HashSet<String>,
}

impl CrowdEntryContractSettlementAdapter {
    fn open(
        settlements_csv: impl AsRef<Path>,
        advice_settlements_csv: impl AsRef<Path>,
    ) -> anyhow::Result<Self> {
        let settlements_csv = settlements_csv.as_ref().to_path_buf();
        let advice_settlements_csv = advice_settlements_csv.as_ref().to_path_buf();
        initialize_csv(
            &settlements_csv,
            CONTRACT_SETTLEMENT_CSV_HEADER,
            CsvHeaderPolicy::RotateTimestampedLegacyExtensionOnMismatch,
        )?;
        let delivered = load_settlement_ids(&settlements_csv)?;
        initialize_csv(
            &advice_settlements_csv,
            CONTRACT_ADVICE_SETTLEMENT_CSV_HEADER,
            CsvHeaderPolicy::RotateTimestampedLegacyExtensionOnMismatch,
        )?;
        let advice_delivered = load_settlement_ids(&advice_settlements_csv)?;
        Ok(Self {
            settlements_csv,
            delivered,
            advice_settlements_csv,
            advice_delivered,
        })
    }
}

impl SettlementAdapter for CrowdEntryContractSettlementAdapter {
    fn lane(&self) -> SettlementLane {
        SettlementLane::CrowdEntryForecast
    }

    fn adapter_version(&self) -> &'static str {
        CONTRACT_ADAPTER_VERSION
    }

    fn result_version(&self) -> &'static str {
        CONTRACT_RESULT_VERSION
    }

    fn resolve(
        &self,
        task: &StoredSettlementTask,
        evidence: &SettlementEvidence,
    ) -> anyhow::Result<serde_json::Value> {
        ensure!(
            task.payload_version == CONTRACT_PAYLOAD_VERSION,
            "unsupported crowd-entry contract payload version {}",
            task.payload_version
        );
        let payload: CrowdEntryContractSettlementPayload =
            serde_json::from_value(task.payload_json.clone())
                .context("invalid crowd-entry contract settlement payload")?;
        Ok(serde_json::to_value(resolve_crowd_entry_contract_payload(
            &payload, evidence,
        )?)?)
    }

    fn deliver(&mut self, result: &StoredSettlementResult) -> anyhow::Result<DeliveryReceipt> {
        let row: CrowdEntryContractSettlementResult =
            serde_json::from_value(result.result_json.clone())
                .context("invalid crowd-entry contract settlement result")?;
        let settlement_id = &row.base.settlement_id;
        let base_already_present = self.delivered.contains(settlement_id);
        let advice_already_present = self.advice_delivered.contains(settlement_id);
        if !base_already_present {
            append_csv_row(
                &self.settlements_csv,
                CONTRACT_SETTLEMENT_CSV_HEADER,
                &contract_settlement_fields(&row),
                CsvHeaderPolicy::RotateTimestampedLegacyExtensionOnMismatch,
            )?;
            self.delivered.insert(settlement_id.clone());
        }
        if !advice_already_present {
            append_csv_row(
                &self.advice_settlements_csv,
                CONTRACT_ADVICE_SETTLEMENT_CSV_HEADER,
                &contract_advice_settlement_fields(&row),
                CsvHeaderPolicy::RotateTimestampedLegacyExtensionOnMismatch,
            )?;
            self.advice_delivered.insert(settlement_id.clone());
        }
        Ok(DeliveryReceipt {
            already_present: base_already_present && advice_already_present,
            notification: None,
        })
    }
}

pub struct CrowdEntryContractSettlementRuntime {
    kernel: SettlementKernel,
    dispatcher: SettlementDispatcher,
}

impl std::fmt::Debug for CrowdEntryContractSettlementRuntime {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("CrowdEntryContractSettlementRuntime")
    }
}

impl CrowdEntryContractSettlementRuntime {
    pub fn open(
        database_path: impl AsRef<Path>,
        settlements_csv: impl AsRef<Path>,
        advice_settlements_csv: impl AsRef<Path>,
        config: &Config,
    ) -> anyhow::Result<Self> {
        let database_path = database_path.as_ref();
        ensure!(
            normalize_path(database_path)?
                != normalize_path(Path::new(&config.settlement.database_path))?,
            "crowd-entry contract settlement database overlaps configured settlement database"
        );
        let adapter =
            CrowdEntryContractSettlementAdapter::open(settlements_csv, advice_settlements_csv)?;
        let kernel = SettlementKernel::new(SqliteSettlementStore::open(
            database_path,
            config.settlement.busy_timeout_ms,
        )?);
        let mut registry = AdapterRegistry::new();
        registry.register(Box::new(adapter))?;
        let dispatcher = SettlementDispatcher::new(
            SqliteSettlementStore::open(database_path, config.settlement.busy_timeout_ms)?,
            registry,
            config.settlement.delivery_retry_base_ms,
            config.settlement.delivery_retry_max_ms,
        );
        Ok(Self { kernel, dispatcher })
    }

    pub fn register(
        &mut self,
        registered: &RegisteredContract,
        now_ms: i64,
        max_lag_ms: i64,
    ) -> anyhow::Result<Registration> {
        self.kernel
            .register(&contract_task_draft(registered, max_lag_ms)?, now_ms)
    }

    pub fn observe_trades(
        &mut self,
        trades: impl IntoIterator<Item = SettlementTrade>,
    ) -> anyhow::Result<Vec<SettlementEvidence>> {
        self.kernel.observe_trades(trades)
    }

    pub fn dispatch_due(&mut self, now_ms: i64) -> anyhow::Result<SettlementDispatchReport> {
        self.dispatcher.dispatch_due_report(now_ms)
    }
}

fn settlement_fields(row: &CrowdEntrySettlementResult) -> Vec<String> {
    vec![
        row.schema_version.clone(),
        row.result_version.clone(),
        row.settlement_id.clone(),
        row.forecast_id.clone(),
        row.direction.as_str().to_owned(),
        row.signal_ts_ms.to_string(),
        row.window_start_ms.to_string(),
        row.target_ts_ms.to_string(),
        row.actual_ts_ms.to_string(),
        row.lag_ms.to_string(),
        row.timely.to_string(),
        row.outcome.clone(),
        row.entry_price.to_string(),
        row.settlement_price.to_string(),
        row.intent_observation_protocol.clone(),
        row.observed_aggressive_direction
            .map(ForecastDirection::as_str)
            .unwrap_or_default()
            .to_owned(),
        row.intent_prediction_correct
            .map(|value| value.to_string())
            .unwrap_or_default(),
        row.event_direction.clone().unwrap_or_default(),
        optional_f64(row.follow_result_r),
        optional_f64(row.fade_result_r),
        optional_f64(row.mfe_bps),
        optional_f64(row.mae_bps),
        row.price_protocol.clone(),
    ]
}

fn contract_settlement_fields(row: &CrowdEntryContractSettlementResult) -> Vec<String> {
    let mut base = settlement_fields(&row.base);
    let remaining = base.split_off(3);
    base.extend([
        row.contract_id.clone(),
        row.base.forecast_id.clone(),
        row.primary_zone_id.clone(),
        row.resonance_zone_ids.join("|"),
        row.initial_conflict_zone_ids.join("|"),
    ]);
    base.extend(remaining.into_iter().skip(1));
    base
}

fn advice_settlement_fields(row: &CrowdEntrySettlementResult) -> Vec<String> {
    let advice = row
        .advice
        .as_ref()
        .expect("advice settlement fields require frozen advice");
    vec![
        ADVICE_SETTLEMENT_SCHEMA_VERSION.to_owned(),
        advice.advice_version.clone(),
        row.settlement_id.clone(),
        row.forecast_id.clone(),
        row.signal_ts_ms.to_string(),
        row.target_ts_ms.to_string(),
        row.actual_ts_ms.to_string(),
        row.lag_ms.to_string(),
        row.timely.to_string(),
        advice.action.as_str().to_owned(),
        advice
            .recommended_direction
            .map(EventContractDirection::as_str)
            .unwrap_or_default()
            .to_owned(),
        advice.structural_up_probability.to_string(),
        advice.structural_down_probability.to_string(),
        advice.calibrated.to_string(),
        row.event_direction.clone().unwrap_or_default(),
        row.advice_correct
            .map(|value| value.to_string())
            .unwrap_or_default(),
        optional_f64(row.up_probability_squared_error),
        row.entry_price.to_string(),
        row.settlement_price.to_string(),
        row.price_protocol.clone(),
    ]
}

fn contract_advice_settlement_fields(row: &CrowdEntryContractSettlementResult) -> Vec<String> {
    let mut base = advice_settlement_fields(&row.base);
    let remaining = base.split_off(3);
    base.extend([
        row.contract_id.clone(),
        row.base.forecast_id.clone(),
        row.primary_zone_id.clone(),
        row.resonance_zone_ids.join("|"),
        row.initial_conflict_zone_ids.join("|"),
    ]);
    base.extend(remaining.into_iter().skip(1));
    base[0] = CONTRACT_ADVICE_SETTLEMENT_SCHEMA_VERSION.to_owned();
    base
}

fn optional_f64(value: Option<f64>) -> String {
    value.map(|value| value.to_string()).unwrap_or_default()
}

fn load_settlement_ids(path: &Path) -> anyhow::Result<HashSet<String>> {
    let Ok(file) = File::open(path) else {
        return Ok(HashSet::new());
    };
    let mut lines = BufReader::new(file).lines();
    let Some(header) = lines.next().transpose()? else {
        return Ok(HashSet::new());
    };
    let headers = crate::storage::csv::parse_line(&header);
    let Some(id_index) = headers.iter().position(|field| field == "settlement_id") else {
        return Ok(HashSet::new());
    };
    let mut ids = HashSet::new();
    for line in lines {
        let fields = crate::storage::csv::parse_line(&line?);
        if let Some(id) = fields.get(id_index).filter(|id| !id.is_empty()) {
            ids.insert(id.clone());
        }
    }
    Ok(ids)
}

#[cfg(test)]
mod tests {
    use std::{fs, path::PathBuf};

    use chrono::Utc;

    use crate::{
        config::Config,
        crowd_entry::{
            advice::{AdviceAction, EventContractDirection, StructuralAdviceV1},
            contract::{
                CandidateEligibilityV1, ContractBook, ContractBookUpdate, ContractCandidate,
                ContractCandidateBatch, RegisteredContract,
            },
            features::ZoneFeaturesV1,
            forecast::{
                ForecastDirection, ForecastDraft, ForecastId, ForecastState, RegisteredForecast,
                ZoneBand, ZoneId, ZoneSource,
            },
            horizon::SIGNAL_RELATIVE_HORIZON_PROTOCOL,
            monte_carlo::{MonteCarloEstimateV1, MonteCarloParameterSnapshotV1},
            path_monte_carlo::{
                CrowdPathCounts, CrowdPathOutcome, PathMechanism, SettlementRelation,
            },
            probability::CrowdProbabilitiesV1,
            settlement::{
                ADAPTER_VERSION, ADVICE_SETTLEMENT_CSV_HEADER, CROWD_PATH_SETTLEMENT_CSV_HEADER,
                CrowdEntryMonteCarloSettlementPayload, CrowdEntryMonteCarloSettlementRuntime,
                CrowdEntrySettlementPayload, CrowdEntrySettlementResult,
                CrowdEntrySettlementRuntime, INTENT_OBSERVATION_PROTOCOL, LEGACY_PAYLOAD_VERSION,
                MONTE_CARLO_ADAPTER_VERSION, MONTE_CARLO_PAYLOAD_VERSION, PAYLOAD_VERSION,
                RESULT_VERSION, monte_carlo_task_draft, resolve_crowd_entry_monte_carlo_payload,
                resolve_crowd_entry_payload, task_draft, validate_signal_relative_payload,
            },
        },
        event_contract::SETTLEMENT_PRICE_PROTOCOL,
        liquidity::domain::types::DepthPressure,
        settlement::{SettlementEvidence, SettlementId, SettlementTrade},
    };

    fn temp_path(name: &str, extension: &str) -> PathBuf {
        std::env::temp_dir().join(format!(
            "crowd-entry-settlement-{name}-{}-{}.{}",
            std::process::id(),
            Utc::now().timestamp_nanos_opt().unwrap_or_default(),
            extension
        ))
    }

    fn registered(key: &str, direction: ForecastDirection) -> RegisteredForecast {
        let signal_ts_ms = 1_600_000;
        let window_start_ms = 1_200_000;
        let zone = ZoneBand::normalized(100_000.0, 5.0).unwrap();
        let zone_id = ZoneId::new(window_start_ms, zone, ZoneSource::Round).unwrap();
        let mut forecast_id = ForecastId::new(&zone_id, direction);
        if key != "default" {
            let alternate_zone = ZoneId::new(
                window_start_ms,
                ZoneBand::normalized(101_000.0, 5.0).unwrap(),
                ZoneSource::Round,
            )
            .unwrap();
            forecast_id = ForecastId::new(&alternate_zone, direction);
        }
        let draft = ForecastDraft {
            forecast_id,
            zone_id,
            zone,
            sources: vec![ZoneSource::Round],
            direction,
            crowd_probabilities: match direction {
                ForecastDirection::Long => CrowdProbabilitiesV1::new(0.7, 0.2, 0.1).unwrap(),
                ForecastDirection::Short => CrowdProbabilitiesV1::new(0.2, 0.7, 0.1).unwrap(),
            },
            signal_ts_ms,
            window_start_ms,
            target_ts_ms: 1_800_000,
            entry_price: 100_000.0,
        };
        RegisteredForecast {
            best_price: draft.entry_price,
            worst_price: draft.entry_price,
            draft,
            state: ForecastState::Registered,
        }
    }

    fn contract_candidate(center: f64) -> ContractCandidate {
        let signal_ts_ms = 1_623_456;
        let window_start_ms = signal_ts_ms;
        let zone = ZoneBand::normalized(center, 5.0).unwrap();
        let zone_id = ZoneId::new(window_start_ms, zone, ZoneSource::Round).unwrap();
        let probabilities = CrowdProbabilitiesV1::new(0.8, 0.1, 0.1).unwrap();
        ContractCandidate {
            draft: ForecastDraft {
                forecast_id: ForecastId::new(&zone_id, ForecastDirection::Long),
                zone_id,
                zone,
                sources: vec![ZoneSource::Round],
                direction: ForecastDirection::Long,
                crowd_probabilities: probabilities,
                signal_ts_ms,
                window_start_ms,
                target_ts_ms: signal_ts_ms + 600_000,
                entry_price: 100_000.0,
            },
            eligibility: CandidateEligibilityV1 {
                blockers: Vec::new(),
                registration_eligible: true,
            },
            features: ZoneFeaturesV1 {
                observed_at_ms: signal_ts_ms,
                snapshot_age_ms: 100,
                max_snapshot_age_ms: 2_000,
                remaining_window_ms: 200_000,
                current_price: 100_000.0,
                zone_distance_bps: ((100_000.0 / zone.center) - 1.0) * 10_000.0,
                inside_zone: true,
                trade_flow_available: true,
                aggressive_buy_acceleration: Some(2.0),
                aggressive_sell_acceleration: Some(0.5),
                cvd_delta_60s: Some(20.0),
                price_change_60s_bps: Some(4.0),
                oi_change_pct: None,
                oi_age_ms: None,
                oi_is_stale: true,
                bid_change_pct_30s: Some(2.0),
                ask_change_pct_30s: Some(-8.0),
                depth_pressure: DepthPressure::BuyStrengthening,
            },
        }
    }

    fn signal_relative_registered_contract() -> RegisteredContract {
        let mut book = ContractBook::default();
        let batch = ContractCandidateBatch::new(vec![
            contract_candidate(100_200.0),
            contract_candidate(100_000.0),
        ])
        .unwrap();
        let updates = book
            .observe_batch_with_monte_carlo(batch, |_| {
                MonteCarloEstimateV1::ready(
                    1,
                    1_000,
                    100_000.0,
                    100_000.0,
                    0.72,
                    0.18,
                    0.10,
                    0.61,
                    0.39,
                    0.58,
                    0.64,
                    MonteCarloParameterSnapshotV1::default(),
                )
            })
            .unwrap();
        let ContractBookUpdate::Registered(contract) = updates.into_iter().next().unwrap() else {
            panic!("expected contract registration");
        };
        *contract
    }

    fn registered_contract() -> RegisteredContract {
        let mut contract = signal_relative_registered_contract();
        contract.signal_ts_ms = 1_600_000;
        contract.window_start_ms = 1_200_000;
        contract.target_ts_ms = 1_800_000;
        contract
    }

    fn advice(
        registration: &RegisteredForecast,
        action: AdviceAction,
        recommended_direction: Option<EventContractDirection>,
        structural_up_probability: f64,
    ) -> StructuralAdviceV1 {
        StructuralAdviceV1 {
            advice_version: "crowd_entry_structural_advice.v1".to_owned(),
            forecast_id: registration.draft.forecast_id.as_str().to_owned(),
            zone_id: registration.draft.zone_id.as_str().to_owned(),
            signal_ts_ms: registration.draft.signal_ts_ms,
            target_ts_ms: registration.draft.target_ts_ms,
            crowd_direction: registration.draft.direction,
            crowd_strength: 0.8125,
            price_response: 1.0,
            depth_pressure_response: 1.0,
            withdrawal_response: 1.0,
            market_response: 1.0,
            data_quality: 0.9,
            structural_up_probability,
            structural_down_probability: 1.0 - structural_up_probability,
            calibrated: false,
            action,
            recommended_direction,
            reason_codes: vec!["price_up".to_owned()],
            missing_data_codes: vec!["oi".to_owned()],
        }
    }

    fn evidence(
        task: &crate::settlement::SettlementTaskDraft,
        price: f64,
        timely: bool,
    ) -> SettlementEvidence {
        SettlementEvidence {
            settlement_id: task.settlement_id.clone(),
            aggregate_trade_id: 7,
            source: "binance_agg_trade".to_owned(),
            target_ts_ms: 1_800_000,
            actual_ts_ms: if timely { 1_800_001 } else { 1_805_001 },
            price,
            lag_ms: if timely { 1 } else { 5_001 },
            timely,
            aggressive_buy: Some(price >= 100_000.0),
            high_price: Some(price.max(100_000.0)),
            high_ts_ms: Some(1_700_000),
            low_price: Some(price.min(100_000.0)),
            low_ts_ms: Some(1_650_000),
        }
    }

    #[test]
    fn mid_window_forecast_targets_current_wall_clock_boundary() {
        let task =
            task_draft(&registered("default", ForecastDirection::Long), None, 5_000).unwrap();

        assert_eq!(task.target_ts_ms, 1_800_000);
        assert_ne!(task.target_ts_ms, 2_200_000);
        assert_eq!(task.price_protocol, SETTLEMENT_PRICE_PROTOCOL);
        assert_eq!(task.adapter_version, ADAPTER_VERSION);
        assert_eq!(task.payload_version, PAYLOAD_VERSION);
    }

    #[test]
    fn intent_correctness_is_separate_from_follow_and_fade_event_results() {
        let task =
            task_draft(&registered("default", ForecastDirection::Long), None, 5_000).unwrap();
        let payload = serde_json::from_value(task.payload_json).unwrap();
        let evidence = SettlementEvidence {
            settlement_id: task.settlement_id,
            aggregate_trade_id: 7,
            source: "binance_agg_trade".to_owned(),
            target_ts_ms: 1_800_000,
            actual_ts_ms: 1_800_001,
            price: 100_100.0,
            lag_ms: 1,
            timely: true,
            aggressive_buy: Some(false),
            high_price: Some(100_150.0),
            high_ts_ms: Some(1_700_000),
            low_price: Some(99_950.0),
            low_ts_ms: Some(1_650_000),
        };

        let result = resolve_crowd_entry_payload(&payload, &evidence).unwrap();

        assert_eq!(result.intent_prediction_correct, Some(false));
        assert_eq!(
            result.intent_observation_protocol,
            INTENT_OBSERVATION_PROTOCOL
        );
        assert_eq!(result.follow_result_r, Some(0.8));
        assert_eq!(result.fade_result_r, Some(-1.0));
    }

    #[test]
    fn late_evidence_is_invalid_without_win_or_r_values() {
        let task = task_draft(
            &registered("default", ForecastDirection::Short),
            None,
            5_000,
        )
        .unwrap();
        let payload = serde_json::from_value(task.payload_json).unwrap();
        let evidence = SettlementEvidence {
            settlement_id: task.settlement_id,
            aggregate_trade_id: 8,
            source: "binance_agg_trade".to_owned(),
            target_ts_ms: 1_800_000,
            actual_ts_ms: 1_805_001,
            price: 99_900.0,
            lag_ms: 5_001,
            timely: false,
            aggressive_buy: Some(false),
            high_price: Some(100_020.0),
            high_ts_ms: Some(1_700_000),
            low_price: Some(99_850.0),
            low_ts_ms: Some(1_750_000),
        };

        let result = resolve_crowd_entry_payload(&payload, &evidence).unwrap();

        assert_eq!(result.outcome, "INVALID_LATE");
        assert_eq!(result.intent_prediction_correct, None);
        assert_eq!(result.follow_result_r, None);
        assert_eq!(result.fade_result_r, None);
    }

    #[test]
    fn timely_kernel_evidence_delivers_one_independent_csv_row() {
        let database = temp_path("timely", "sqlite3");
        let csv = temp_path("timely", "csv");
        let advice_csv = temp_path("timely-advice", "csv");
        let config = Config::default();
        let mut runtime =
            CrowdEntrySettlementRuntime::open(&database, &csv, &advice_csv, &config).unwrap();
        let registration = registered("default", ForecastDirection::Long);

        runtime
            .register(&registration, None, 1_600_000, 5_000)
            .unwrap();
        runtime
            .observe_trades([SettlementTrade {
                aggregate_trade_id: 9,
                event_ts_ms: 1_800_001,
                price: 100_100.0,
                source: "binance_agg_trade".to_owned(),
                aggressive_buy: Some(true),
            }])
            .unwrap();
        let report = runtime.dispatch_due(1_800_002).unwrap();

        assert_eq!(report.acknowledged_results.len(), 1);
        let result: CrowdEntrySettlementResult =
            serde_json::from_value(report.acknowledged_results[0].result_json.clone()).unwrap();
        assert_eq!(result.result_version, RESULT_VERSION);
        assert!(result.timely);
        assert_eq!(fs::read_to_string(&csv).unwrap().lines().count(), 2);
        drop(runtime);
        let _ = fs::remove_file(database);
        let _ = fs::remove_file(csv);
        let _ = fs::remove_file(advice_csv);
    }

    #[test]
    fn runtime_rejects_existing_configured_settlement_database() {
        let config = Config::default();
        let csv = temp_path("overlap", "csv");

        let error = CrowdEntrySettlementRuntime::open(
            PathBuf::from(&config.settlement.database_path),
            csv,
            temp_path("overlap-advice", "csv"),
            &config,
        )
        .expect_err("crowd-entry runtime must not share the configured database");

        assert!(error.to_string().contains("configured settlement database"));
    }

    #[test]
    fn settlement_id_uses_only_the_crowd_entry_lane() {
        let task =
            task_draft(&registered("default", ForecastDirection::Long), None, 5_000).unwrap();
        assert_eq!(
            task.settlement_id,
            SettlementId::new(
                crate::config::SettlementLane::CrowdEntryForecast,
                registered("default", ForecastDirection::Long)
                    .draft
                    .forecast_id
                    .as_str()
            )
            .unwrap()
        );
    }

    #[test]
    fn v2_task_is_owned_by_contract_and_carries_zone_evidence() {
        let contract = registered_contract();
        let task = super::contract_task_draft(&contract, 5_000).unwrap();
        let payload: super::CrowdEntryContractSettlementPayload =
            serde_json::from_value(task.payload_json.clone()).unwrap();

        assert_eq!(
            task.settlement_id,
            SettlementId::new(
                crate::config::SettlementLane::CrowdEntryForecast,
                contract.contract_id.as_str(),
            )
            .unwrap()
        );
        assert!(!task.settlement_id.as_str().contains("round"));
        assert_eq!(
            payload.primary_zone_id,
            contract.primary.draft.zone_id.as_str()
        );
        assert_eq!(payload.resonance_zone_ids.len(), 1);
        assert_eq!(payload.advice, contract.advice);
    }

    #[test]
    fn v2_runtime_registers_the_same_contract_only_once() {
        let database = temp_path("contract-idempotent", "sqlite3");
        let csv = temp_path("contract-idempotent", "csv");
        let advice_csv = temp_path("contract-idempotent-advice", "csv");
        let config = Config::default();
        let contract = registered_contract();
        let mut runtime =
            super::CrowdEntryContractSettlementRuntime::open(&database, &csv, &advice_csv, &config)
                .unwrap();

        assert!(
            runtime
                .register(&contract, 1_600_000, 5_000)
                .unwrap()
                .inserted
        );
        assert!(
            !runtime
                .register(&contract, 1_600_001, 5_000)
                .unwrap()
                .inserted
        );

        drop(runtime);
        let _ = fs::remove_file(database);
        let _ = fs::remove_file(csv);
        let _ = fs::remove_file(advice_csv);
    }

    #[test]
    fn v2_timely_contract_writes_one_base_and_advice_row_across_restart() {
        let database = temp_path("contract-timely", "sqlite3");
        let csv = temp_path("contract-timely", "csv");
        let advice_csv = temp_path("contract-timely-advice", "csv");
        let config = Config::default();
        let contract = registered_contract();
        let mut runtime =
            super::CrowdEntryContractSettlementRuntime::open(&database, &csv, &advice_csv, &config)
                .unwrap();
        runtime.register(&contract, 1_600_000, 5_000).unwrap();
        runtime
            .observe_trades([SettlementTrade {
                aggregate_trade_id: 91,
                event_ts_ms: 1_800_001,
                price: 100_100.0,
                source: "binance_agg_trade".to_owned(),
                aggressive_buy: Some(true),
            }])
            .unwrap();

        let report = runtime.dispatch_due(1_800_002).unwrap();
        assert_eq!(report.acknowledged_results.len(), 1);
        let result: super::CrowdEntryContractSettlementResult =
            serde_json::from_value(report.acknowledged_results[0].result_json.clone()).unwrap();
        assert_eq!(result.contract_id, contract.contract_id.as_str());
        assert!(result.base.timely);
        drop(runtime);

        let mut reopened =
            super::CrowdEntryContractSettlementRuntime::open(&database, &csv, &advice_csv, &config)
                .unwrap();
        reopened.dispatch_due(1_800_003).unwrap();
        assert_eq!(fs::read_to_string(&csv).unwrap().lines().count(), 2);
        assert_eq!(fs::read_to_string(&advice_csv).unwrap().lines().count(), 2);

        drop(reopened);
        let _ = fs::remove_file(database);
        let _ = fs::remove_file(csv);
        let _ = fs::remove_file(advice_csv);
    }

    #[test]
    fn v2_late_contract_result_is_invalid_without_directional_scores() {
        let contract = registered_contract();
        let task = super::contract_task_draft(&contract, 5_000).unwrap();
        let payload: super::CrowdEntryContractSettlementPayload =
            serde_json::from_value(task.payload_json.clone()).unwrap();

        let result = super::resolve_crowd_entry_contract_payload(
            &payload,
            &evidence(&task, 100_100.0, false),
        )
        .unwrap();

        assert_eq!(result.base.outcome, "INVALID_LATE");
        assert_eq!(result.base.advice_correct, None);
        assert_eq!(result.base.up_probability_squared_error, None);
        assert_eq!(result.base.follow_result_r, None);
    }

    #[test]
    fn new_task_payload_carries_the_exact_frozen_advice() {
        let registration = registered("default", ForecastDirection::Long);
        let frozen = advice(
            &registration,
            AdviceAction::FollowUp,
            Some(EventContractDirection::Up),
            0.719375,
        );

        let task = task_draft(&registration, Some(&frozen), 5_000).unwrap();
        let payload: CrowdEntrySettlementPayload =
            serde_json::from_value(task.payload_json).unwrap();

        assert_eq!(task.payload_version, PAYLOAD_VERSION);
        assert_eq!(payload.advice, Some(frozen));
    }

    #[test]
    fn timely_up_advice_records_correctness_and_squared_probability_error() {
        let registration = registered("default", ForecastDirection::Long);
        let frozen = advice(
            &registration,
            AdviceAction::FollowUp,
            Some(EventContractDirection::Up),
            0.72,
        );
        let task = task_draft(&registration, Some(&frozen), 5_000).unwrap();
        let payload = serde_json::from_value(task.payload_json.clone()).unwrap();

        let result =
            resolve_crowd_entry_payload(&payload, &evidence(&task, 100_100.0, true)).unwrap();

        assert_eq!(result.advice, Some(frozen));
        assert_eq!(result.advice_correct, Some(true));
        assert_eq!(
            result.up_probability_squared_error,
            Some((0.72_f64 - 1.0).powi(2))
        );
    }

    #[test]
    fn timely_down_event_scores_up_probability_against_zero() {
        let registration = registered("default", ForecastDirection::Long);
        let frozen = advice(
            &registration,
            AdviceAction::FadeDown,
            Some(EventContractDirection::Down),
            0.28,
        );
        let task = task_draft(&registration, Some(&frozen), 5_000).unwrap();
        let payload = serde_json::from_value(task.payload_json.clone()).unwrap();

        let result =
            resolve_crowd_entry_payload(&payload, &evidence(&task, 99_900.0, true)).unwrap();

        assert_eq!(result.advice_correct, Some(true));
        assert_eq!(result.up_probability_squared_error, Some(0.28_f64.powi(2)));
    }

    #[test]
    fn observe_has_probability_diagnostic_without_directional_correctness() {
        let registration = registered("default", ForecastDirection::Long);
        let frozen = advice(&registration, AdviceAction::Observe, None, 0.50);
        let task = task_draft(&registration, Some(&frozen), 5_000).unwrap();
        let payload = serde_json::from_value(task.payload_json.clone()).unwrap();

        let result =
            resolve_crowd_entry_payload(&payload, &evidence(&task, 100_100.0, true)).unwrap();

        assert_eq!(result.advice_correct, None);
        assert_eq!(result.up_probability_squared_error, Some(0.25));
    }

    #[test]
    fn late_advice_settlement_has_no_correctness_or_probability_error() {
        let registration = registered("default", ForecastDirection::Long);
        let frozen = advice(
            &registration,
            AdviceAction::FollowUp,
            Some(EventContractDirection::Up),
            0.72,
        );
        let task = task_draft(&registration, Some(&frozen), 5_000).unwrap();
        let payload = serde_json::from_value(task.payload_json.clone()).unwrap();

        let result =
            resolve_crowd_entry_payload(&payload, &evidence(&task, 100_100.0, false)).unwrap();

        assert_eq!(result.advice_correct, None);
        assert_eq!(result.up_probability_squared_error, None);
    }

    #[test]
    fn legacy_payload_without_advice_remains_deserializable() {
        let registration = registered("default", ForecastDirection::Long);
        let task = task_draft(&registration, None, 5_000).unwrap();
        let mut payload_json = task.payload_json;
        payload_json.as_object_mut().unwrap().remove("advice");

        let payload: CrowdEntrySettlementPayload = serde_json::from_value(payload_json).unwrap();

        assert_eq!(LEGACY_PAYLOAD_VERSION, "crowd_entry_forecast_payload.v1");
        assert_eq!(payload.advice, None);
    }

    #[test]
    fn advice_settlement_csv_is_restart_idempotent() {
        let database = temp_path("advice-idempotent", "sqlite3");
        let csv = temp_path("advice-idempotent-base", "csv");
        let advice_csv = temp_path("advice-idempotent", "csv");
        let config = Config::default();
        let registration = registered("default", ForecastDirection::Long);
        let frozen = advice(
            &registration,
            AdviceAction::FollowUp,
            Some(EventContractDirection::Up),
            0.72,
        );
        let mut runtime =
            CrowdEntrySettlementRuntime::open(&database, &csv, &advice_csv, &config).unwrap();
        runtime
            .register(&registration, Some(&frozen), 1_600_000, 5_000)
            .unwrap();
        runtime
            .observe_trades([SettlementTrade {
                aggregate_trade_id: 9,
                event_ts_ms: 1_800_001,
                price: 100_100.0,
                source: "binance_agg_trade".to_owned(),
                aggressive_buy: Some(true),
            }])
            .unwrap();
        runtime.dispatch_due(1_800_002).unwrap();
        drop(runtime);

        let mut reopened =
            CrowdEntrySettlementRuntime::open(&database, &csv, &advice_csv, &config).unwrap();
        reopened.dispatch_due(1_800_003).unwrap();

        let contents = fs::read_to_string(&advice_csv).unwrap();
        assert_eq!(contents.lines().next(), Some(ADVICE_SETTLEMENT_CSV_HEADER));
        assert_eq!(contents.lines().count(), 2);
        let _ = fs::remove_file(database);
        let _ = fs::remove_file(csv);
        let _ = fs::remove_file(advice_csv);
    }

    fn signal_relative_payload() -> CrowdEntryMonteCarloSettlementPayload {
        let estimate = MonteCarloEstimateV1::ready(
            77,
            20_000,
            100.0,
            100.0,
            0.70,
            0.20,
            0.10,
            0.57,
            0.43,
            0.54,
            0.61,
            MonteCarloParameterSnapshotV1::default(),
        )
        .unwrap();
        CrowdEntryMonteCarloSettlementPayload {
            horizon_protocol: SIGNAL_RELATIVE_HORIZON_PROTOCOL.to_owned(),
            contract_id: "crowd-entry-signal-10m:v1:1623456:2223456".to_owned(),
            forecast_id: "crowd-entry-contract-v3:1623456:2223456".to_owned(),
            signal_ts_ms: 1_623_456,
            window_start_ms: 1_623_456,
            target_ts_ms: 2_223_456,
            window_open_price: 100.0,
            signal_price: 100.0,
            monte_carlo: estimate,
            final_probability: None,
        }
    }

    fn monte_carlo_evidence(
        payload: &CrowdEntryMonteCarloSettlementPayload,
        price: f64,
        timely: bool,
    ) -> SettlementEvidence {
        SettlementEvidence {
            settlement_id: SettlementId::new(
                crate::config::SettlementLane::CrowdEntryForecast,
                &payload.contract_id,
            )
            .unwrap(),
            aggregate_trade_id: 9,
            source: "binance_agg_trade".to_owned(),
            target_ts_ms: payload.target_ts_ms,
            actual_ts_ms: payload.target_ts_ms + if timely { 1 } else { 5_001 },
            price,
            lag_ms: if timely { 1 } else { 5_001 },
            timely,
            aggressive_buy: Some(price >= payload.signal_price),
            high_price: Some(price.max(payload.signal_price)),
            high_ts_ms: Some(payload.signal_ts_ms + 300_000),
            low_price: Some(price.min(payload.signal_price)),
            low_ts_ms: Some(payload.signal_ts_ms + 200_000),
        }
    }

    #[test]
    fn monte_carlo_task_targets_signal_plus_six_hundred_seconds() {
        let mut contract = signal_relative_registered_contract();
        contract.monte_carlo = Some(
            MonteCarloEstimateV1::ready(
                77,
                20_000,
                contract.entry_price,
                contract.entry_price,
                0.70,
                0.20,
                0.10,
                0.57,
                0.43,
                0.54,
                0.61,
                MonteCarloParameterSnapshotV1::default(),
            )
            .unwrap(),
        );

        let task = monte_carlo_task_draft(&contract, 5_000).unwrap();

        assert_eq!(task.target_ts_ms, contract.signal_ts_ms + 600_000);
        assert_eq!(task.payload_version, "crowd_entry_monte_carlo_payload.v3");
        assert_eq!(task.adapter_version, "crowd_entry_monte_carlo_adapter.v4");
        assert_eq!(task.payload_version, MONTE_CARLO_PAYLOAD_VERSION);
        assert_eq!(task.adapter_version, MONTE_CARLO_ADAPTER_VERSION);
        assert_eq!(
            task.payload_json["horizon_protocol"],
            crate::crowd_entry::horizon::SIGNAL_RELATIVE_HORIZON_PROTOCOL
        );
    }

    #[test]
    fn settlement_direction_compares_with_trigger_price() {
        let payload = signal_relative_payload();
        let evidence = monte_carlo_evidence(&payload, 99.0, true);

        let result = resolve_crowd_entry_monte_carlo_payload(&payload, &evidence).unwrap();

        assert_eq!(result.event_direction.as_deref(), Some("down"));
        assert_eq!(result.window_open_price, 100.0);
        assert_eq!(result.signal_price, 100.0);
        assert_eq!(result.settlement_price, 99.0);
        assert_eq!(result.up_probability_squared_error, Some(0.57_f64.powi(2)));
        assert_eq!(result.monte_carlo.seed, 77);
    }

    #[test]
    fn old_wall_clock_payload_is_not_signal_relative() {
        let mut payload = signal_relative_payload();
        payload.window_start_ms = 1_200_000;
        payload.target_ts_ms = 1_800_000;

        let error = validate_signal_relative_payload(&payload)
            .expect_err("legacy wall-clock payload must not enter the signal protocol");

        assert!(error.to_string().contains("signal-relative"));
    }

    #[test]
    fn equal_price_is_flat_and_late_evidence_has_no_direction() {
        let payload = signal_relative_payload();
        let flat = resolve_crowd_entry_monte_carlo_payload(
            &payload,
            &monte_carlo_evidence(&payload, payload.signal_price, true),
        )
        .unwrap();
        let late = resolve_crowd_entry_monte_carlo_payload(
            &payload,
            &monte_carlo_evidence(&payload, 99.0, false),
        )
        .unwrap();

        assert_eq!(flat.event_direction.as_deref(), Some("flat"));
        assert_eq!(flat.up_probability_squared_error, None);
        assert_eq!(late.event_direction, None);
        assert_eq!(late.up_probability_squared_error, None);
    }

    fn estimate_with_path(direction: ForecastDirection) -> MonteCarloEstimateV1 {
        let mut estimate = MonteCarloEstimateV1::ready(
            77,
            20_000,
            100.0,
            100.0,
            0.70,
            0.20,
            0.10,
            0.57,
            0.43,
            0.54,
            0.61,
            MonteCarloParameterSnapshotV1::default(),
        )
        .unwrap();
        let mut counts = CrowdPathCounts::default();
        counts.record(CrowdPathOutcome::SweepReverse, true, true, true);
        let adverse_center = match direction {
            ForecastDirection::Long => 99.0,
            ForecastDirection::Short => 101.0,
        };
        estimate.crowd_path = Some(
            counts
                .into_estimate(
                    direction,
                    ZoneBand::normalized(100.0, 10.0).unwrap(),
                    ZoneBand::normalized(adverse_center, 10.0).unwrap(),
                )
                .unwrap(),
        );
        estimate
    }

    fn path_payload(direction: ForecastDirection) -> CrowdEntryMonteCarloSettlementPayload {
        CrowdEntryMonteCarloSettlementPayload {
            horizon_protocol: SIGNAL_RELATIVE_HORIZON_PROTOCOL.to_owned(),
            contract_id: "crowd-entry-signal-10m:v1:1600000:2200000".to_owned(),
            forecast_id: "crowd-entry-contract-v3:1600000:2200000".to_owned(),
            signal_ts_ms: 1_600_000,
            window_start_ms: 1_600_000,
            target_ts_ms: 2_200_000,
            window_open_price: 100.0,
            signal_price: 100.0,
            monte_carlo: estimate_with_path(direction),
            final_probability: None,
        }
    }

    #[test]
    fn long_path_settlement_observes_adverse_touch_reclaim_and_opposite_close() {
        let payload = path_payload(ForecastDirection::Long);
        let evidence = SettlementEvidence {
            settlement_id: SettlementId::new(
                crate::config::SettlementLane::CrowdEntryForecast,
                &payload.contract_id,
            )
            .unwrap(),
            aggregate_trade_id: 9,
            source: "binance_agg_trade".to_owned(),
            target_ts_ms: payload.target_ts_ms,
            actual_ts_ms: payload.target_ts_ms + 1,
            price: 99.95,
            lag_ms: 1,
            timely: true,
            aggressive_buy: Some(false),
            high_price: Some(100.50),
            high_ts_ms: Some(1_700_000),
            low_price: Some(98.90),
            low_ts_ms: Some(1_650_000),
        };

        let result = resolve_crowd_entry_monte_carlo_payload(&payload, &evidence).unwrap();
        let observed = result.crowd_path_observation.unwrap();

        assert!(observed.entry_zone_touched);
        assert!(observed.adverse_zone_touched);
        assert!(observed.reclaimed_by_settlement);
        assert_eq!(observed.terminal_relation, "opposite");
        assert_eq!(
            observed.settlement_relation,
            Some(SettlementRelation::Opposite)
        );
        assert_eq!(
            observed.path_mechanism,
            Some(PathMechanism::LiquiditySweepReclaim)
        );
    }

    #[test]
    fn short_path_settlement_uses_upper_adverse_zone_and_short_reclaim_boundary() {
        let payload = path_payload(ForecastDirection::Short);
        let evidence = SettlementEvidence {
            settlement_id: SettlementId::new(
                crate::config::SettlementLane::CrowdEntryForecast,
                &payload.contract_id,
            )
            .unwrap(),
            aggregate_trade_id: 10,
            source: "binance_agg_trade".to_owned(),
            target_ts_ms: payload.target_ts_ms,
            actual_ts_ms: payload.target_ts_ms + 1,
            price: 100.05,
            lag_ms: 1,
            timely: true,
            aggressive_buy: Some(true),
            high_price: Some(101.10),
            high_ts_ms: Some(1_650_000),
            low_price: Some(99.80),
            low_ts_ms: Some(1_700_000),
        };

        let result = resolve_crowd_entry_monte_carlo_payload(&payload, &evidence).unwrap();
        let observed = result.crowd_path_observation.unwrap();

        assert!(observed.entry_zone_touched);
        assert!(observed.adverse_zone_touched);
        assert!(observed.reclaimed_by_settlement);
        assert_eq!(observed.terminal_relation, "opposite");
    }

    #[test]
    fn legacy_monte_carlo_payload_without_path_estimate_has_no_fake_path_observation() {
        let mut payload = path_payload(ForecastDirection::Long);
        payload.monte_carlo.crowd_path = None;
        let legacy_evidence = SettlementEvidence {
            settlement_id: SettlementId::new(
                crate::config::SettlementLane::CrowdEntryForecast,
                &payload.contract_id,
            )
            .unwrap(),
            aggregate_trade_id: 11,
            source: "binance_agg_trade".to_owned(),
            target_ts_ms: payload.target_ts_ms,
            actual_ts_ms: payload.target_ts_ms + 1,
            price: 100.1,
            lag_ms: 1,
            timely: true,
            aggressive_buy: Some(true),
            high_price: Some(100.1),
            high_ts_ms: Some(1_700_000),
            low_price: Some(100.0),
            low_ts_ms: Some(1_650_000),
        };

        let result = resolve_crowd_entry_monte_carlo_payload(&payload, &legacy_evidence).unwrap();

        assert_eq!(result.crowd_path_observation, None);
    }

    #[test]
    fn legacy_v1_path_estimate_does_not_fabricate_two_axis_observation() {
        let mut payload = path_payload(ForecastDirection::Long);
        payload.monte_carlo.crowd_path.as_mut().unwrap().joint_v2 = None;
        let evidence = SettlementEvidence {
            settlement_id: SettlementId::new(
                crate::config::SettlementLane::CrowdEntryForecast,
                &payload.contract_id,
            )
            .unwrap(),
            aggregate_trade_id: 12,
            source: "binance_agg_trade".to_owned(),
            target_ts_ms: payload.target_ts_ms,
            actual_ts_ms: payload.target_ts_ms + 1,
            price: 99.95,
            lag_ms: 1,
            timely: true,
            aggressive_buy: Some(false),
            high_price: Some(100.50),
            high_ts_ms: Some(1_700_000),
            low_price: Some(98.90),
            low_ts_ms: Some(1_650_000),
        };

        let result = resolve_crowd_entry_monte_carlo_payload(&payload, &evidence).unwrap();
        let observed = result.crowd_path_observation.unwrap();

        assert_eq!(observed.settlement_relation, None);
        assert_eq!(observed.path_mechanism, None);
        assert_eq!(observed.terminal_relation, "opposite");
    }

    #[test]
    fn monte_carlo_settlement_csv_is_idempotent_across_restart() {
        let database = temp_path("mc-idempotent", "sqlite3");
        let csv = temp_path("mc-idempotent", "csv");
        let path_csv = temp_path("crowd-path-idempotent", "csv");
        let config = Config::default();
        let mut contract = signal_relative_registered_contract();
        let mut estimate = MonteCarloEstimateV1::ready(
            91,
            20_000,
            contract.entry_price,
            contract.entry_price,
            0.60,
            0.30,
            0.10,
            0.57,
            0.43,
            0.54,
            0.61,
            MonteCarloParameterSnapshotV1::default(),
        )
        .unwrap();
        let mut counts = CrowdPathCounts::default();
        counts.record(CrowdPathOutcome::Follow, true, true, false);
        estimate.crowd_path = Some(
            counts
                .into_estimate(
                    ForecastDirection::Long,
                    contract.primary.draft.zone,
                    ZoneBand::normalized(99_800.0, 5.0).unwrap(),
                )
                .unwrap(),
        );
        contract.monte_carlo = Some(estimate);
        let mut runtime =
            CrowdEntryMonteCarloSettlementRuntime::open(&database, &csv, &path_csv, &config)
                .unwrap();
        runtime.register(&contract, 1_600_000, 5_000).unwrap();
        runtime
            .observe_trades([SettlementTrade {
                aggregate_trade_id: 11,
                event_ts_ms: contract.target_ts_ms + 1,
                price: 100_100.0,
                source: "binance_agg_trade".to_owned(),
                aggressive_buy: Some(true),
            }])
            .unwrap();
        runtime.dispatch_due(contract.target_ts_ms + 2).unwrap();
        drop(runtime);

        let mut reopened =
            CrowdEntryMonteCarloSettlementRuntime::open(&database, &csv, &path_csv, &config)
                .unwrap();
        reopened.dispatch_due(contract.target_ts_ms + 3).unwrap();
        let acknowledged = reopened
            .acknowledged_result(&contract.contract_id)
            .unwrap()
            .expect("acknowledged result should remain queryable after restart");

        assert_eq!(fs::read_to_string(&csv).unwrap().lines().count(), 2);
        assert_eq!(
            acknowledged.settlement_id.as_str(),
            format!("crowd_entry_forecast:{}", contract.contract_id.as_str())
        );
        assert!(acknowledged.acknowledged_at_ms.is_some());
        let path_contents = fs::read_to_string(&path_csv).unwrap();
        assert_eq!(
            path_contents.lines().next(),
            Some(CROWD_PATH_SETTLEMENT_CSV_HEADER)
        );
        assert_eq!(path_contents.lines().count(), 2);
        assert!(path_contents.contains("crowd_entry_path_mc.v2"));
        assert!(CROWD_PATH_SETTLEMENT_CSV_HEADER.contains("actual_settlement_relation"));
        assert!(CROWD_PATH_SETTLEMENT_CSV_HEADER.contains("actual_path_mechanism"));
        let _ = fs::remove_file(database);
        let _ = fs::remove_file(csv);
        let _ = fs::remove_file(path_csv);
    }

    #[test]
    fn pending_monte_carlo_payloads_survive_runtime_reopen() {
        let database = temp_path("mc-pending-reopen", "sqlite3");
        let csv = temp_path("mc-pending-reopen", "csv");
        let path_csv = temp_path("mc-pending-reopen-path", "csv");
        let config = Config::default();
        let mut contract = signal_relative_registered_contract();
        let mut estimate = MonteCarloEstimateV1::ready(
            77,
            20_000,
            contract.entry_price,
            contract.entry_price,
            0.70,
            0.20,
            0.10,
            0.57,
            0.43,
            0.54,
            0.61,
            MonteCarloParameterSnapshotV1::default(),
        )
        .unwrap();
        let mut counts = CrowdPathCounts::default();
        counts.record(CrowdPathOutcome::SweepReverse, true, true, true);
        estimate.crowd_path = Some(
            counts
                .into_estimate(
                    ForecastDirection::Long,
                    contract.primary.draft.zone,
                    ZoneBand::normalized(99_800.0, 5.0).unwrap(),
                )
                .unwrap(),
        );
        contract.monte_carlo = Some(estimate);
        let expected = contract.monte_carlo.as_ref().unwrap();
        let expected_path = expected.crowd_path.as_ref().unwrap();

        let mut runtime =
            CrowdEntryMonteCarloSettlementRuntime::open(&database, &csv, &path_csv, &config)
                .unwrap();
        runtime.register(&contract, 1_600_000, 5_000).unwrap();
        drop(runtime);

        let reopened =
            CrowdEntryMonteCarloSettlementRuntime::open(&database, &csv, &path_csv, &config)
                .unwrap();
        let payloads = reopened.pending_payloads().unwrap();

        assert_eq!(payloads.len(), 1);
        let restored = &payloads[0];
        let restored_path = restored.monte_carlo.crowd_path.as_ref().unwrap();
        assert_eq!(restored.horizon_protocol, SIGNAL_RELATIVE_HORIZON_PROTOCOL);
        assert_eq!(restored.contract_id, contract.contract_id.as_str());
        assert_eq!(restored.signal_ts_ms, contract.signal_ts_ms);
        assert_eq!(restored.window_start_ms, restored.signal_ts_ms);
        assert_eq!(restored.target_ts_ms, contract.target_ts_ms);
        assert_eq!(restored.target_ts_ms - restored.signal_ts_ms, 600_000);
        assert_eq!(restored.signal_price, contract.entry_price);
        assert_eq!(restored.window_open_price, restored.signal_price);
        assert_eq!(restored.monte_carlo.seed, expected.seed);
        assert!((restored_path.entry_zone.lower - expected_path.entry_zone.lower).abs() < 1e-9);
        assert!((restored_path.entry_zone.upper - expected_path.entry_zone.upper).abs() < 1e-9);
        assert!(
            (restored_path.adverse_liquidity_zone.lower
                - expected_path.adverse_liquidity_zone.lower)
                .abs()
                < 1e-9
        );
        assert!(
            (restored_path.adverse_liquidity_zone.upper
                - expected_path.adverse_liquidity_zone.upper)
                .abs()
                < 1e-9
        );

        drop(reopened);
        let _ = fs::remove_file(database);
        let _ = fs::remove_file(csv);
        let _ = fs::remove_file(path_csv);
    }
}
