use anyhow::ensure;
use serde::{Deserialize, Serialize};

use crate::alpha::TenMinutePricingContextV1;

const TEN_MINUTE_MS: i64 = 600_000;
const ONE_MINUTE_MS: i64 = 60_000;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct M0CoreAdmissionConfigV1 {
    pub expected_adapter_version: String,
    pub expected_payload_version: String,
    pub expected_result_version: String,
    pub expected_feature_version: String,
    pub expected_protocol_hash: String,
    pub expected_price_protocol: String,
    pub sample_capture_max_delay_ms: i64,
    pub max_settlement_lag_ms: i64,
}

impl M0CoreAdmissionConfigV1 {
    fn validate(&self) -> anyhow::Result<()> {
        ensure!(
            !self.expected_adapter_version.trim().is_empty()
                && !self.expected_payload_version.trim().is_empty()
                && !self.expected_result_version.trim().is_empty()
                && !self.expected_feature_version.trim().is_empty()
                && !self.expected_protocol_hash.trim().is_empty()
                && !self.expected_price_protocol.trim().is_empty(),
            "M0 core admission protocol identity must be complete"
        );
        ensure!(
            (0..ONE_MINUTE_MS).contains(&self.sample_capture_max_delay_ms),
            "M0 capture delay must be within one minute"
        );
        ensure!(
            self.max_settlement_lag_ms >= 0,
            "M0 settlement lag must be non-negative"
        );
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct M0CorePayloadV1 {
    pub feature_version: String,
    pub protocol_hash: String,
    pub sample_id: String,
    pub event_cluster_id: String,
    pub sample_time_ms: i64,
    pub target_settlement_ms: i64,
    pub entry_price: f64,
    pub strike_price: f64,
    pub raw_structural_up_probability: f64,
    pub context: TenMinutePricingContextV1,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct M0CoreTaskV1 {
    pub settlement_id: String,
    pub state: String,
    pub adapter_version: String,
    pub payload_version: String,
    pub target_ts_ms: i64,
    pub price_protocol: String,
    pub payload: M0CorePayloadV1,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct M0CoreEvidenceV1 {
    pub source: String,
    pub target_ts_ms: i64,
    pub actual_ts_ms: i64,
    pub price: f64,
    pub lag_ms: i64,
    pub timely: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct M0CoreResultIdentityV1 {
    pub result_version: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum M0RejectionReasonV1 {
    LateSettlement,
    Unsettled,
    NonM0,
    CaptureDelay,
    DuplicateEvent,
    ProtocolMismatch,
    TargetMismatch,
    ContextMismatch,
    EvidenceMismatch,
    ResultMismatch,
    ContractConflict,
    CsvReconciliationMismatch,
    FutureSource,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct M0RejectedRowV1 {
    pub settlement_id: String,
    pub event_cluster_id: Option<String>,
    pub reason: M0RejectionReasonV1,
    pub detail: String,
}

impl std::fmt::Display for M0RejectedRowV1 {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(formatter, "{}: {}", self.detail, self.settlement_id)
    }
}

impl std::error::Error for M0RejectedRowV1 {}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct M0CoreRowV1 {
    pub schema_version: String,
    pub settlement_id: String,
    pub event_cluster_id: String,
    pub sample_id: String,
    pub window_start_ms: i64,
    pub sample_time_ms: i64,
    pub target_ms: i64,
    pub evidence_ts_ms: i64,
    pub settlement_lag_ms: i64,
    pub settlement_source: String,
    pub entry_price: f64,
    pub strike_price: f64,
    pub settlement_price: f64,
    pub actual_up: f64,
    pub flat: bool,
    pub raw_structural_up_probability: f64,
    pub feature_version: String,
    pub protocol_hash: String,
    pub feature_context: TenMinutePricingContextV1,
}

pub fn admit_m0_core_row(
    task: M0CoreTaskV1,
    evidence: Option<M0CoreEvidenceV1>,
    result: Option<M0CoreResultIdentityV1>,
    config: &M0CoreAdmissionConfigV1,
) -> Result<M0CoreRowV1, M0RejectedRowV1> {
    if let Err(error) = config.validate() {
        return Err(reject(
            &task,
            M0RejectionReasonV1::ProtocolMismatch,
            error.to_string(),
        ));
    }
    if task.adapter_version != config.expected_adapter_version
        || task.payload_version != config.expected_payload_version
        || task.price_protocol != config.expected_price_protocol
        || task.payload.feature_version != config.expected_feature_version
        || task.payload.protocol_hash != config.expected_protocol_hash
    {
        return Err(reject(
            &task,
            M0RejectionReasonV1::ProtocolMismatch,
            "M0 task protocol identity does not match the declared dataset protocol",
        ));
    }
    if task.state != "acknowledged" {
        return Err(reject(
            &task,
            M0RejectionReasonV1::Unsettled,
            "M0 settlement task is not acknowledged",
        ));
    }
    let Some(result) = result else {
        return Err(reject(
            &task,
            M0RejectionReasonV1::Unsettled,
            "M0 settlement result is absent",
        ));
    };
    if result.result_version != config.expected_result_version {
        return Err(reject(
            &task,
            M0RejectionReasonV1::ResultMismatch,
            "M0 settlement result version is incompatible",
        ));
    }

    let payload = &task.payload;
    let context = &payload.context;
    let window_start_ms = context.base.window_start_ms;
    let elapsed_ms = payload.sample_time_ms.saturating_sub(window_start_ms);
    if !(0..ONE_MINUTE_MS).contains(&elapsed_ms) {
        return Err(reject(
            &task,
            M0RejectionReasonV1::NonM0,
            "sample is outside the first minute",
        ));
    }
    if elapsed_ms > config.sample_capture_max_delay_ms {
        return Err(reject(
            &task,
            M0RejectionReasonV1::CaptureDelay,
            "M0 sample exceeds the capture-delay limit",
        ));
    }
    if task.target_ts_ms != payload.target_settlement_ms
        || payload.target_settlement_ms != window_start_ms.saturating_add(TEN_MINUTE_MS)
        || context.base.target_settlement_ms != payload.target_settlement_ms
    {
        return Err(reject(
            &task,
            M0RejectionReasonV1::TargetMismatch,
            "M0 task, payload, and context target clocks disagree",
        ));
    }
    if context.schema_version != "ten_minute_pricing_context.v1"
        || context.generated_at_ms != payload.sample_time_ms
        || context.base.generated_at_ms != payload.sample_time_ms
        || context.order_book.generated_at_ms != payload.sample_time_ms
    {
        return Err(reject(
            &task,
            M0RejectionReasonV1::ContextMismatch,
            "M0 context is not aligned to the sample clock",
        ));
    }
    if context.base.strike_price != Some(payload.strike_price)
        || !finite_positive(payload.entry_price)
        || !finite_positive(payload.strike_price)
        || !payload.raw_structural_up_probability.is_finite()
        || !(0.0..=1.0).contains(&payload.raw_structural_up_probability)
    {
        return Err(reject(
            &task,
            M0RejectionReasonV1::ContractConflict,
            "M0 contract or probability fields are invalid",
        ));
    }

    let Some(evidence) = evidence else {
        return Err(reject(
            &task,
            M0RejectionReasonV1::Unsettled,
            "M0 settlement evidence is absent",
        ));
    };
    if !evidence.timely || evidence.lag_ms < 0 || evidence.lag_ms > config.max_settlement_lag_ms {
        return Err(reject(
            &task,
            M0RejectionReasonV1::LateSettlement,
            "M0 settlement evidence exceeds the lag limit",
        ));
    }
    if evidence.source != "AggTradeLast"
        || evidence.target_ts_ms != payload.target_settlement_ms
        || evidence.actual_ts_ms.saturating_sub(evidence.target_ts_ms) != evidence.lag_ms
        || !finite_positive(evidence.price)
    {
        return Err(reject(
            &task,
            M0RejectionReasonV1::EvidenceMismatch,
            "M0 evidence source, clock, or price is inconsistent",
        ));
    }

    let flat = same_contract_price(evidence.price, payload.strike_price);
    let actual_up = if flat || evidence.price < payload.strike_price {
        0.0
    } else {
        1.0
    };
    let mut feature_context = payload.context.clone();
    feature_context.base.mfe_bps = None;
    feature_context.base.mae_bps = None;
    feature_context.base.strike_cross_count = 0;

    Ok(M0CoreRowV1 {
        schema_version: "ten_minute_m0_core.v1".to_string(),
        settlement_id: task.settlement_id,
        event_cluster_id: payload.event_cluster_id.clone(),
        sample_id: payload.sample_id.clone(),
        window_start_ms,
        sample_time_ms: payload.sample_time_ms,
        target_ms: payload.target_settlement_ms,
        evidence_ts_ms: evidence.actual_ts_ms,
        settlement_lag_ms: evidence.lag_ms,
        settlement_source: evidence.source,
        entry_price: payload.entry_price,
        strike_price: payload.strike_price,
        settlement_price: evidence.price,
        actual_up,
        flat,
        raw_structural_up_probability: payload.raw_structural_up_probability,
        feature_version: payload.feature_version.clone(),
        protocol_hash: payload.protocol_hash.clone(),
        feature_context,
    })
}

fn reject(
    task: &M0CoreTaskV1,
    reason: M0RejectionReasonV1,
    detail: impl Into<String>,
) -> M0RejectedRowV1 {
    M0RejectedRowV1 {
        settlement_id: task.settlement_id.clone(),
        event_cluster_id: Some(task.payload.event_cluster_id.clone()),
        reason,
        detail: detail.into(),
    }
}

fn finite_positive(value: f64) -> bool {
    value.is_finite() && value > 0.0
}

fn same_contract_price(left: f64, right: f64) -> bool {
    let tolerance = left.abs().max(right.abs()).max(1.0) * 1e-10;
    (left - right).abs() <= tolerance
}
