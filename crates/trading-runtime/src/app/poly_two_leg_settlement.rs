use super::{
    poly_two_leg_samples::{
        MARKOUT_HEADER, PendingPolyTwoLegSample, fixed_payoff_outcome, log_return_bps,
        markout_fields, settlement_id,
    },
    recorder::RuntimeRecorder,
    settlement_support::{CsvSettlementResult, CsvSettlementSink},
};
use crate::{
    config::{Config, SettlementLane},
    event_contract::SETTLEMENT_PRICE_PROTOCOL,
    settlement::{
        DeliveryReceipt, SettlementAdapter, SettlementAdapterContract,
        SettlementCompatibilityContract, SettlementEvidence, SettlementId, SettlementTaskDraft,
        StoredSettlementResult, StoredSettlementTask, resolve_typed_payload,
    },
};
use anyhow::Context;
use trading_infra::storage::managed_csv::CsvHeaderPolicy;

pub(super) const ADAPTER_VERSION: &str = "poly_two_leg_adapter.v1";
pub(super) const PAYLOAD_VERSION: &str = "poly_two_leg_payload.v1";
pub(super) const RESULT_VERSION: &str = "poly_two_leg_result.v1";

pub(super) fn task_draft(
    payload: &PendingPolyTwoLegSample,
    max_lag_ms: i64,
) -> anyhow::Result<SettlementTaskDraft> {
    let external_id = settlement_id(payload);
    SettlementTaskDraft::new(
        SettlementLane::PolyTwoLeg,
        &external_id,
        format!("poly-two-leg:{external_id}"),
        ADAPTER_VERSION,
        PAYLOAD_VERSION,
        serde_json::to_value(payload)?,
        payload.target_settlement_ms,
        max_lag_ms,
        SETTLEMENT_PRICE_PROTOCOL,
        true,
    )
}

pub(super) fn resolve_poly_two_leg_payload(
    payload: &PendingPolyTwoLegSample,
    evidence: &SettlementEvidence,
) -> anyhow::Result<CsvSettlementResult> {
    let external_id = settlement_id(payload);
    let expected_id = SettlementId::new(SettlementLane::PolyTwoLeg, &external_id)?;
    evidence.ensure_matches(&expected_id, None, "two-leg")?;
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
    Ok(CsvSettlementResult {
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
    sink: CsvSettlementSink,
    recorder: RuntimeRecorder,
}

impl PolyTwoLegSettlementAdapter {
    pub(super) fn new(config: &Config) -> Self {
        Self {
            sink: CsvSettlementSink::new(
                config.poly_two_leg_research.markouts_path.clone().into(),
                &["settlement_id"],
            ),
            recorder: RuntimeRecorder::new(config),
        }
    }
}

impl SettlementAdapter for PolyTwoLegSettlementAdapter {
    fn contract(&self) -> SettlementAdapterContract {
        SettlementAdapterContract::new(SettlementLane::PolyTwoLeg, ADAPTER_VERSION, RESULT_VERSION)
    }

    fn resolve(
        &self,
        task: &StoredSettlementTask,
        evidence: &SettlementEvidence,
    ) -> anyhow::Result<serde_json::Value> {
        resolve_typed_payload(task, evidence, resolve_poly_two_leg_payload)
    }

    fn deliver(&mut self, result: &StoredSettlementResult) -> anyhow::Result<DeliveryReceipt> {
        let result: CsvSettlementResult = result.decode_result()?;
        let external_id = result
            .fields
            .get(1)
            .context("two-leg result is missing settlement id")?
            .clone();
        let recorder = &self.recorder;
        let already_present = self.sink.deliver_once(&external_id, |markouts_path| {
            recorder.record_csv_row_confirmed(
                markouts_path,
                MARKOUT_HEADER,
                result.fields,
                CsvHeaderPolicy::RotateTimestampedLegacyExtensionOnMismatch,
            )
        })?;
        Ok(DeliveryReceipt::silent(already_present))
    }
}
