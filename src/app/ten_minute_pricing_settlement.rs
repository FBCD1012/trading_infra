use std::path::PathBuf;

use anyhow::{Context, ensure};
use serde::{Deserialize, Serialize};

use super::{
    csv_writer::{CsvHeaderPolicy, append_csv_row},
    settlement_reconciliation::CsvDeliveryIndex,
    ten_minute_pricing::{
        MARKOUT_HEADER, PendingTenMinutePricing, log_return_bps, markout_fields,
        same_contract_price, settlement_id,
    },
};
use crate::{
    config::{SettlementLane, SettlementLaneMode},
    event_contract::{EventContractPayoff, EventOutcome},
    settlement::{
        DeliveryReceipt, SettlementAdapter, SettlementCompatibilityContract, SettlementEvidence,
        SettlementId, SettlementTaskDraft, StoredSettlementResult, StoredSettlementTask,
    },
};

pub(super) const ADAPTER_VERSION: &str = "ten_minute_pricing_adapter.v1";
pub(super) const PAYLOAD_VERSION: &str = "ten_minute_pricing_payload.v1";
pub(super) const RESULT_VERSION: &str = "ten_minute_pricing_result.v1";

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(super) struct TenMinutePricingAdapterResult {
    pub fields: Vec<String>,
    pub compatibility: SettlementCompatibilityContract,
}

pub(super) fn task_draft(
    payload: &PendingTenMinutePricing,
    max_lag_ms: i64,
) -> anyhow::Result<SettlementTaskDraft> {
    let external_id = settlement_id(payload);
    Ok(SettlementTaskDraft {
        settlement_id: SettlementId::new(SettlementLane::TenMinutePricing, &external_id)?,
        trace_id: format!("ten-minute-pricing:{external_id}"),
        lane: SettlementLane::TenMinutePricing,
        adapter_version: ADAPTER_VERSION.into(),
        payload_version: PAYLOAD_VERSION.into(),
        payload_json: serde_json::to_value(payload)?,
        target_ts_ms: payload.target_settlement_ms,
        max_lag_ms,
        price_protocol: "first-post-boundary-agg-trade.v1".into(),
        track_extrema: true,
    })
}

pub(super) fn resolve_ten_minute_payload(
    payload: &PendingTenMinutePricing,
    evidence: &SettlementEvidence,
) -> anyhow::Result<TenMinutePricingAdapterResult> {
    let external_id = settlement_id(payload);
    let expected_id = SettlementId::new(SettlementLane::TenMinutePricing, &external_id)?;
    ensure!(
        evidence.settlement_id == expected_id,
        "ten-minute evidence does not match payload"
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
    let (outcome, up_result_r, up_win) = if evidence.timely {
        let event_outcome = if same_contract_price(evidence.price, payload.strike_price) {
            EventOutcome::Flat
        } else if evidence.price > payload.strike_price {
            EventOutcome::Win
        } else {
            EventOutcome::Loss
        };
        (
            match event_outcome {
                EventOutcome::Win => "WIN",
                EventOutcome::Loss => "LOSS",
                EventOutcome::Flat => "FLAT",
            },
            Some(EventContractPayoff::standard().realized_r(event_outcome)),
            Some(event_outcome == EventOutcome::Win),
        )
    } else {
        ("INVALID_LATE", None, None)
    };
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
    Ok(TenMinutePricingAdapterResult {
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

pub(super) struct TenMinutePricingSettlementAdapter {
    markouts_path: PathBuf,
    mode: SettlementLaneMode,
    delivery_index: CsvDeliveryIndex,
}

impl TenMinutePricingSettlementAdapter {
    pub(super) fn new(markouts_path: PathBuf, mode: SettlementLaneMode) -> Self {
        Self {
            markouts_path,
            mode,
            delivery_index: CsvDeliveryIndex::default(),
        }
    }
}

impl SettlementAdapter for TenMinutePricingSettlementAdapter {
    fn lane(&self) -> SettlementLane {
        SettlementLane::TenMinutePricing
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
        let payload: PendingTenMinutePricing = serde_json::from_value(task.payload_json.clone())
            .context("invalid ten-minute settlement payload")?;
        Ok(serde_json::to_value(resolve_ten_minute_payload(
            &payload, evidence,
        )?)?)
    }

    fn deliver(&mut self, result: &StoredSettlementResult) -> anyhow::Result<DeliveryReceipt> {
        let result: TenMinutePricingAdapterResult =
            serde_json::from_value(result.result_json.clone())
                .context("invalid ten-minute settlement result")?;
        if self.mode == SettlementLaneMode::Shadow {
            return Ok(DeliveryReceipt {
                already_present: false,
                notification: None,
            });
        }
        ensure!(
            self.mode == SettlementLaneMode::Kernel,
            "ten-minute adapter cannot deliver official output in legacy mode"
        );
        let external_id = result
            .fields
            .get(3)
            .context("ten-minute result is missing settlement id")?
            .clone();
        let already_present =
            self.delivery_index
                .contains(&self.markouts_path, &["settlement_id"], &external_id)?;
        if !already_present {
            append_csv_row(
                &self.markouts_path,
                MARKOUT_HEADER,
                &result.fields,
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
