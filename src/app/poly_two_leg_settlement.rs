use anyhow::{Context, ensure};
use serde::{Deserialize, Serialize};

use super::{
    csv_writer::CsvHeaderPolicy,
    poly_two_leg_samples::{
        MARKOUT_HEADER, PendingPolyTwoLegSample, fixed_payoff_outcome, log_return_bps,
        markout_fields, settlement_id,
    },
    recorder::RuntimeRecorder,
    settlement_reconciliation::CsvDeliveryIndex,
};
use crate::{
    config::{Config, SettlementLane, SettlementLaneMode},
    event_contract::SETTLEMENT_PRICE_PROTOCOL,
    settlement::{
        DeliveryReceipt, SettlementAdapter, SettlementCompatibilityContract, SettlementEvidence,
        SettlementId, SettlementTaskDraft, StoredSettlementResult, StoredSettlementTask,
    },
};

pub(super) const ADAPTER_VERSION: &str = "poly_two_leg_adapter.v1";
pub(super) const PAYLOAD_VERSION: &str = "poly_two_leg_payload.v1";
pub(super) const RESULT_VERSION: &str = "poly_two_leg_result.v1";

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(super) struct PolyTwoLegAdapterResult {
    pub fields: Vec<String>,
    pub compatibility: SettlementCompatibilityContract,
}

pub(super) fn task_draft(
    payload: &PendingPolyTwoLegSample,
    max_lag_ms: i64,
) -> anyhow::Result<SettlementTaskDraft> {
    let external_id = settlement_id(payload);
    Ok(SettlementTaskDraft {
        settlement_id: SettlementId::new(SettlementLane::PolyTwoLeg, &external_id)?,
        trace_id: format!("poly-two-leg:{external_id}"),
        lane: SettlementLane::PolyTwoLeg,
        adapter_version: ADAPTER_VERSION.into(),
        payload_version: PAYLOAD_VERSION.into(),
        payload_json: serde_json::to_value(payload)?,
        target_ts_ms: payload.target_settlement_ms,
        max_lag_ms,
        price_protocol: SETTLEMENT_PRICE_PROTOCOL.into(),
        track_extrema: true,
    })
}

pub(super) fn resolve_poly_two_leg_payload(
    payload: &PendingPolyTwoLegSample,
    evidence: &SettlementEvidence,
) -> anyhow::Result<PolyTwoLegAdapterResult> {
    let external_id = settlement_id(payload);
    let expected_id = SettlementId::new(SettlementLane::PolyTwoLeg, &external_id)?;
    ensure!(
        evidence.settlement_id == expected_id,
        "two-leg evidence does not match payload"
    );
    let mut payload = payload.clone();
    payload.best_price = payload
        .best_price
        .max(evidence.high_price.unwrap_or(evidence.price))
        .max(evidence.price);
    payload.worst_price = payload
        .worst_price
        .min(evidence.low_price.unwrap_or(evidence.price))
        .min(evidence.price);
    let (outcome, up_result_r, up_win) =
        fixed_payoff_outcome(evidence.timely, payload.strike_price, evidence.price);
    let fields = markout_fields(
        &payload,
        evidence.actual_ts_ms,
        evidence.lag_ms,
        evidence.timely,
        evidence.price,
        up_win,
        outcome,
        up_result_r,
    )?;
    ensure!(
        fields.len() == MARKOUT_HEADER.split(',').count(),
        "Poly two-leg adapter schema/row width mismatch"
    );
    Ok(PolyTwoLegAdapterResult {
        compatibility: SettlementCompatibilityContract {
            settlement_id: expected_id,
            price: evidence.price,
            outcome: outcome.into(),
            lag_ms: evidence.lag_ms,
            mfe_bps: Some(log_return_bps(payload.entry_price, payload.best_price)),
            mae_bps: Some(log_return_bps(payload.entry_price, payload.worst_price)),
        },
        fields,
    })
}

pub(super) struct PolyTwoLegSettlementAdapter {
    markouts_path: std::path::PathBuf,
    mode: SettlementLaneMode,
    recorder: RuntimeRecorder,
    delivery_index: CsvDeliveryIndex,
}

impl PolyTwoLegSettlementAdapter {
    pub(super) fn new(config: &Config, mode: SettlementLaneMode) -> Self {
        Self {
            markouts_path: config.poly_two_leg_research.markouts_path.clone().into(),
            mode,
            recorder: RuntimeRecorder::new(config),
            delivery_index: CsvDeliveryIndex::default(),
        }
    }
}

impl SettlementAdapter for PolyTwoLegSettlementAdapter {
    fn lane(&self) -> SettlementLane {
        SettlementLane::PolyTwoLeg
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
        let payload: PendingPolyTwoLegSample = serde_json::from_value(task.payload_json.clone())
            .context("invalid two-leg settlement payload")?;
        Ok(serde_json::to_value(resolve_poly_two_leg_payload(
            &payload, evidence,
        )?)?)
    }

    fn deliver(&mut self, result: &StoredSettlementResult) -> anyhow::Result<DeliveryReceipt> {
        let result: PolyTwoLegAdapterResult = serde_json::from_value(result.result_json.clone())
            .context("invalid two-leg settlement result")?;
        if self.mode == SettlementLaneMode::Shadow {
            return Ok(DeliveryReceipt {
                already_present: false,
                notification: None,
            });
        }
        ensure!(
            self.mode == SettlementLaneMode::Kernel,
            "two-leg adapter cannot deliver official output in legacy mode"
        );
        let external_id = result
            .fields
            .get(1)
            .context("two-leg result is missing settlement id")?
            .clone();
        let already_present =
            self.delivery_index
                .contains(&self.markouts_path, &["settlement_id"], &external_id)?;
        if !already_present {
            self.recorder.record_csv_row_confirmed(
                &self.markouts_path,
                MARKOUT_HEADER,
                result.fields,
                CsvHeaderPolicy::RotateTimestampedLegacyExtensionOnMismatch,
            )?;
            self.delivery_index.insert(external_id);
        }
        Ok(DeliveryReceipt {
            already_present,
            notification: None,
        })
    }
}
