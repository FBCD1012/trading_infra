use std::path::PathBuf;

use anyhow::{Context, ensure};
use serde::{Deserialize, Serialize};

use super::microstructure_samples::{
    MICROSTRUCTURE_MARKOUT_HEADER, MicrostructureMarkoutRow, PendingMicrostructureMarkout,
    microstructure_markout_fields,
};
use crate::{
    config::SettlementLane,
    event_contract::SETTLEMENT_PRICE_PROTOCOL,
    settlement::{
        DeliveryReceipt, SettlementAdapter, SettlementAdapterContract,
        SettlementCompatibilityContract, SettlementEvidence, SettlementId, SettlementTaskDraft,
        StoredSettlementResult, StoredSettlementTask,
    },
};
use trading_infra::settlement_csv::CsvDeliveryIndex;
use trading_infra::storage::managed_csv::{CsvHeaderPolicy, append_csv_row};

pub(super) const ADAPTER_VERSION: &str = "microstructure_adapter.v1";
pub(super) const PAYLOAD_VERSION: &str = "microstructure_payload.v1";
pub(super) const RESULT_VERSION: &str = "microstructure_result.v1";

#[derive(Debug, Clone, Serialize, Deserialize)]
struct MicrostructurePayload {
    sample: PendingMicrostructureMarkout,
    horizon_sec: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(super) struct MicrostructureAdapterResult {
    pub fields: Option<Vec<String>>,
    pub compatibility: SettlementCompatibilityContract,
    pub observation_id: String,
    pub horizon_sec: u64,
    pub timely: bool,
}

pub(super) fn task_draft(
    sample: &PendingMicrostructureMarkout,
    horizon_sec: u64,
    max_lag_ms: i64,
) -> anyhow::Result<SettlementTaskDraft> {
    ensure!(horizon_sec > 0, "microstructure horizon must be positive");
    let external_key = format!("{}:{horizon_sec}", sample.observation_id());
    let mut sample_json = serde_json::to_value(sample)?;
    sample_json
        .as_object_mut()
        .context("microstructure sample payload must be an object")?
        .remove("next_horizon_index");
    Ok(SettlementTaskDraft {
        settlement_id: SettlementId::new(SettlementLane::Microstructure, &external_key)?,
        trace_id: format!("microstructure:{external_key}"),
        lane: SettlementLane::Microstructure,
        adapter_version: ADAPTER_VERSION.into(),
        payload_version: PAYLOAD_VERSION.into(),
        payload_json: serde_json::json!({
            "sample": sample_json,
            "horizon_sec": horizon_sec,
        }),
        target_ts_ms: sample
            .sample_ts_ms()
            .saturating_add((horizon_sec as i64).saturating_mul(1_000)),
        max_lag_ms,
        price_protocol: SETTLEMENT_PRICE_PROTOCOL.into(),
        track_extrema: false,
    })
}

fn resolve_payload(
    payload: &MicrostructurePayload,
    evidence: &SettlementEvidence,
) -> anyhow::Result<MicrostructureAdapterResult> {
    let expected_id = SettlementId::new(
        SettlementLane::Microstructure,
        format!(
            "{}:{}",
            payload.sample.observation_id(),
            payload.horizon_sec
        ),
    )?;
    ensure!(
        evidence.settlement_id == expected_id,
        "microstructure evidence does not match payload"
    );
    let expected_target = payload
        .sample
        .sample_ts_ms()
        .saturating_add((payload.horizon_sec as i64).saturating_mul(1_000));
    ensure!(
        evidence.target_ts_ms == expected_target,
        "microstructure evidence target does not match payload"
    );
    let fields = evidence.timely.then(|| {
        microstructure_markout_fields(&MicrostructureMarkoutRow::from_pending_evidence(
            &payload.sample,
            evidence.price,
            evidence.actual_ts_ms,
            payload.horizon_sec,
        ))
    });
    Ok(MicrostructureAdapterResult {
        fields,
        compatibility: SettlementCompatibilityContract {
            settlement_id: expected_id,
            price: evidence.price,
            outcome: if evidence.timely {
                "MARKOUT".into()
            } else {
                "INVALID_LATE".into()
            },
            lag_ms: evidence.lag_ms,
            mfe_bps: None,
            mae_bps: None,
        },
        observation_id: payload.sample.observation_id().to_owned(),
        horizon_sec: payload.horizon_sec,
        timely: evidence.timely,
    })
}

pub(super) struct MicrostructureSettlementAdapter {
    markout_path: PathBuf,
    slo_dir: PathBuf,
    retention: crate::storage::StorageRetention,
    delivery_index: CsvDeliveryIndex,
}

impl MicrostructureSettlementAdapter {
    pub(super) fn new(config: &crate::config::Config) -> Self {
        Self {
            markout_path: config.alert.microstructure_markouts_csv_path.clone().into(),
            slo_dir: config.slo.artifacts_dir.clone().into(),
            retention: crate::storage::StorageRetention {
                max_file_bytes: config.storage.max_file_bytes,
                max_archives: config.storage.max_archives,
            },
            delivery_index: CsvDeliveryIndex::default(),
        }
    }
}

impl SettlementAdapter for MicrostructureSettlementAdapter {
    fn contract(&self) -> SettlementAdapterContract {
        SettlementAdapterContract::new(
            SettlementLane::Microstructure,
            ADAPTER_VERSION,
            RESULT_VERSION,
        )
    }

    fn resolve(
        &self,
        task: &StoredSettlementTask,
        evidence: &SettlementEvidence,
    ) -> anyhow::Result<serde_json::Value> {
        let payload: MicrostructurePayload = serde_json::from_value(task.payload_json.clone())
            .context("invalid microstructure settlement payload")?;
        Ok(serde_json::to_value(resolve_payload(&payload, evidence)?)?)
    }

    fn deliver(&mut self, result: &StoredSettlementResult) -> anyhow::Result<DeliveryReceipt> {
        let result: MicrostructureAdapterResult =
            serde_json::from_value(result.result_json.clone())
                .context("invalid microstructure settlement result")?;
        let key = format!("{}|{}", result.observation_id, result.horizon_sec);
        let already_present = self.delivery_index.deliver_once(
            &self.markout_path,
            &["observation_id", "horizon_sec"],
            &key,
            || {
                if let Some(fields) = &result.fields {
                    ensure!(
                        fields.len() == MICROSTRUCTURE_MARKOUT_HEADER.split(',').count(),
                        "microstructure adapter schema/row width mismatch"
                    );
                    crate::storage::rotate_compressed_if_needed(
                        &self.markout_path,
                        self.retention,
                    )?;
                    append_csv_row(
                        &self.markout_path,
                        MICROSTRUCTURE_MARKOUT_HEADER,
                        fields,
                        CsvHeaderPolicy::RotateDotLegacyOnMismatch,
                    )?;
                } else {
                    crate::slo::append_feed_observation_jsonl(
                        &self.slo_dir,
                        "microstructure_markout_timeliness",
                        crate::slo::FeedObservation::dropped(1),
                    )?;
                }
                Ok(())
            },
        )?;
        Ok(DeliveryReceipt::silent(already_present))
    }
}
