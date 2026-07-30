use std::path::PathBuf;

use anyhow::{Context, ensure};
use serde::{Deserialize, Serialize};

use super::{
    alpha_context_samples::{
        ALPHA_CONTEXT_HEADER, PendingAlphaContext, settlement_compatibility, settlement_fields,
    },
    csv_writer::{CsvHeaderPolicy, append_csv_row},
    settlement_reconciliation::CsvDeliveryIndex,
};
use crate::{
    config::{SettlementLane, SettlementLaneMode},
    event_contract::SETTLEMENT_PRICE_PROTOCOL,
    settlement::{
        DeliveryReceipt, SettlementAdapter, SettlementCompatibilityContract, SettlementEvidence,
        SettlementId, SettlementTaskDraft, StoredSettlementResult, StoredSettlementTask,
    },
};

pub(super) const ADAPTER_VERSION: &str = "alpha_context_adapter.v1";
pub(super) const PAYLOAD_VERSION: &str = "alpha_context_payload.v1";
pub(super) const RESULT_VERSION: &str = "alpha_context_result.v1";

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(super) struct AlphaContextAdapterResult {
    pub fields: Vec<String>,
    pub compatibility: SettlementCompatibilityContract,
}

pub(super) fn task_draft(
    payload: &PendingAlphaContext,
    max_lag_ms: i64,
) -> anyhow::Result<SettlementTaskDraft> {
    let settlement_id = SettlementId::new(SettlementLane::AlphaContext, &payload.sample_id)?;
    Ok(SettlementTaskDraft {
        trace_id: format!("alpha-context:{}", payload.sample_id),
        settlement_id,
        lane: SettlementLane::AlphaContext,
        adapter_version: ADAPTER_VERSION.into(),
        payload_version: PAYLOAD_VERSION.into(),
        payload_json: serde_json::to_value(payload)?,
        target_ts_ms: payload
            .sample_ts_ms
            .saturating_add(crate::event_contract::SETTLEMENT_HORIZON_SECS as i64 * 1_000),
        max_lag_ms,
        price_protocol: SETTLEMENT_PRICE_PROTOCOL.into(),
        track_extrema: true,
    })
}

pub(super) fn resolve_alpha_context_payload(
    payload: &PendingAlphaContext,
    evidence: &SettlementEvidence,
) -> anyhow::Result<AlphaContextAdapterResult> {
    let expected_id = SettlementId::new(SettlementLane::AlphaContext, &payload.sample_id)?;
    ensure!(
        evidence.settlement_id == expected_id,
        "alpha context evidence does not match payload"
    );
    let expected_target = payload
        .sample_ts_ms
        .saturating_add(crate::event_contract::SETTLEMENT_HORIZON_SECS as i64 * 1_000);
    ensure!(
        evidence.target_ts_ms == expected_target,
        "alpha context evidence target does not match payload"
    );

    let mut payload = payload.clone();
    for price in [
        evidence.high_price,
        evidence.low_price,
        Some(evidence.price),
    ]
    .into_iter()
    .flatten()
    {
        super::alpha_context_samples::update_excursion(&mut payload, price);
    }
    let fields = settlement_fields(
        &payload,
        evidence.price,
        evidence.actual_ts_ms,
        evidence.timely,
    );
    ensure!(
        fields.len() == ALPHA_CONTEXT_HEADER.split(',').count(),
        "alpha context adapter schema/row width mismatch"
    );
    let compatibility = settlement_compatibility(
        &payload,
        evidence.price,
        evidence.actual_ts_ms,
        evidence.timely,
    )?;
    Ok(AlphaContextAdapterResult {
        fields,
        compatibility,
    })
}

pub(super) struct AlphaContextSettlementAdapter {
    markouts_path: PathBuf,
    retention: crate::storage::StorageRetention,
    mode: SettlementLaneMode,
    delivery_index: CsvDeliveryIndex,
}

impl AlphaContextSettlementAdapter {
    pub(super) fn new(
        markouts_path: PathBuf,
        retention: crate::storage::StorageRetention,
        mode: SettlementLaneMode,
    ) -> Self {
        Self {
            markouts_path,
            retention,
            mode,
            delivery_index: CsvDeliveryIndex::default(),
        }
    }
}

impl SettlementAdapter for AlphaContextSettlementAdapter {
    fn lane(&self) -> SettlementLane {
        SettlementLane::AlphaContext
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
        let payload: PendingAlphaContext = serde_json::from_value(task.payload_json.clone())
            .context("invalid alpha context settlement payload")?;
        Ok(serde_json::to_value(resolve_alpha_context_payload(
            &payload, evidence,
        )?)?)
    }

    fn deliver(&mut self, result: &StoredSettlementResult) -> anyhow::Result<DeliveryReceipt> {
        let result: AlphaContextAdapterResult = serde_json::from_value(result.result_json.clone())
            .context("invalid alpha context settlement result")?;
        if self.mode == SettlementLaneMode::Shadow {
            return Ok(DeliveryReceipt {
                already_present: false,
                notification: None,
            });
        }
        ensure!(
            self.mode == SettlementLaneMode::Kernel,
            "alpha context adapter cannot deliver official output in legacy mode"
        );
        let settlement_id = result
            .fields
            .get(1)
            .context("alpha context result is missing settlement id")?
            .clone();
        let already_present = self.delivery_index.contains(
            &self.markouts_path,
            &["settlement_id"],
            &settlement_id,
        )?;
        if !already_present {
            crate::storage::rotate_compressed_if_needed(&self.markouts_path, self.retention)?;
            append_csv_row(
                &self.markouts_path,
                ALPHA_CONTEXT_HEADER,
                &result.fields,
                CsvHeaderPolicy::RotateTimestampedLegacyExtensionOnMismatch,
            )?;
            self.delivery_index.insert(settlement_id);
        }
        Ok(DeliveryReceipt {
            already_present,
            notification: None,
        })
    }
}
