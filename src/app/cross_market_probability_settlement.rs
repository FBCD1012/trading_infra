use std::path::PathBuf;

use anyhow::{Context, ensure};
use serde::{Deserialize, Serialize};

use super::{
    cross_market_probability::{
        PendingGuidanceSample, SIGNAL_HEADER, classify_guidance_settlement,
        format_settlement_message, outcome_label, settlement_fields,
    },
    csv_writer::{CsvHeaderPolicy, append_csv_row},
    settlement_reconciliation::CsvDeliveryIndex,
};
use crate::{
    alpha::{ConsensusCalibrationObservation, SettledProbabilityObservation},
    config::{SettlementLane, SettlementLaneMode},
    event_contract::SETTLEMENT_PRICE_PROTOCOL,
    settlement::{
        DeliveryReceipt, SettlementAdapter, SettlementCompatibilityContract, SettlementEvidence,
        SettlementId, SettlementTaskDraft, StoredSettlementResult, StoredSettlementTask,
    },
};

pub(super) const ADAPTER_VERSION: &str = "cross_market_probability_adapter.v1";
pub(super) const PAYLOAD_VERSION: &str = "cross_market_probability_payload.v1";
pub(super) const RESULT_VERSION: &str = "cross_market_probability_result.v1";

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(super) struct CrossMarketProbabilityDomainEvent {
    pub consensus: ConsensusCalibrationObservation,
    pub fair: SettledProbabilityObservation,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(super) struct CrossMarketProbabilityAdapterResult {
    pub fields: Vec<String>,
    pub compatibility: SettlementCompatibilityContract,
    pub notification: String,
    pub domain_event: Option<CrossMarketProbabilityDomainEvent>,
}

pub(super) fn task_draft(
    payload: &PendingGuidanceSample,
    max_lag_ms: i64,
) -> anyhow::Result<SettlementTaskDraft> {
    let settlement_id = SettlementId::new(
        SettlementLane::CrossMarketProbability,
        &payload.event_cluster_id,
    )?;
    Ok(SettlementTaskDraft {
        trace_id: format!("cross-market-probability:{}", payload.event_cluster_id),
        settlement_id,
        lane: SettlementLane::CrossMarketProbability,
        adapter_version: ADAPTER_VERSION.into(),
        payload_version: PAYLOAD_VERSION.into(),
        payload_json: serde_json::to_value(payload)?,
        target_ts_ms: payload.signal_ts_ms.saturating_add(
            i64::try_from(payload.horizon_secs)
                .unwrap_or(i64::MAX)
                .saturating_mul(1_000),
        ),
        max_lag_ms,
        price_protocol: SETTLEMENT_PRICE_PROTOCOL.into(),
        track_extrema: false,
    })
}

pub(super) fn resolve_cross_market_payload(
    payload: &PendingGuidanceSample,
    evidence: &SettlementEvidence,
) -> anyhow::Result<CrossMarketProbabilityAdapterResult> {
    let expected_id = SettlementId::new(
        SettlementLane::CrossMarketProbability,
        &payload.event_cluster_id,
    )?;
    ensure!(
        evidence.settlement_id == expected_id,
        "cross-market evidence does not match payload"
    );
    ensure!(
        evidence.target_ts_ms
            == payload.signal_ts_ms.saturating_add(
                i64::try_from(payload.horizon_secs)
                    .unwrap_or(i64::MAX)
                    .saturating_mul(1_000)
            ),
        "cross-market evidence target does not match payload"
    );
    let max_lag_ms = if evidence.timely {
        evidence.lag_ms
    } else {
        evidence.lag_ms.saturating_sub(1).max(0)
    };
    let settlement = classify_guidance_settlement(
        payload.signal_ts_ms,
        payload.horizon_secs,
        evidence.actual_ts_ms,
        payload.entry_price,
        evidence.price,
        payload.research_direction,
        max_lag_ms,
    );
    ensure!(
        settlement.timely == evidence.timely,
        "cross-market timeliness differs from kernel evidence"
    );
    let domain_event = match (settlement.outcome, settlement.up_win) {
        (Some(outcome), Some(up_win)) if outcome != crate::event_contract::EventOutcome::Flat => {
            Some(CrossMarketProbabilityDomainEvent {
                consensus: ConsensusCalibrationObservation {
                    event_cluster_id: payload.event_cluster_id.clone(),
                    settled_ts_ms: settlement.actual_markout_ts_ms,
                    raw_up_probability: payload.raw_market_up_probability,
                    up_win,
                },
                fair: SettledProbabilityObservation {
                    event_cluster_id: payload.event_cluster_id.clone(),
                    signal_ts_ms: payload.signal_ts_ms,
                    settled_ts_ms: settlement.actual_markout_ts_ms,
                    up_win,
                    alpha_rule_id: payload.alpha_rule_id.clone(),
                    flow_state: payload.flow_state.clone(),
                    cvd_trend: payload.cvd_trend.clone(),
                    depth_pressure: payload.depth_pressure.clone(),
                    vp_position: payload.vp_position.clone(),
                    market_regime: payload.market_regime.clone(),
                },
            })
        }
        _ => None,
    };
    let fields = settlement_fields(payload, settlement, evidence.price);
    ensure!(
        fields.len() == SIGNAL_HEADER.split(',').count(),
        "cross-market adapter schema/row width mismatch"
    );
    Ok(CrossMarketProbabilityAdapterResult {
        fields,
        compatibility: SettlementCompatibilityContract {
            settlement_id: expected_id,
            price: evidence.price,
            outcome: outcome_label(settlement.outcome).into(),
            lag_ms: settlement.lag_ms,
            mfe_bps: None,
            mae_bps: None,
        },
        notification: format_settlement_message(
            payload.action,
            payload.research_direction,
            settlement,
        ),
        domain_event,
    })
}

pub(super) struct CrossMarketProbabilitySettlementAdapter {
    signals_path: PathBuf,
    mode: SettlementLaneMode,
    delivery_index: CsvDeliveryIndex,
}

impl CrossMarketProbabilitySettlementAdapter {
    pub(super) fn new(signals_path: PathBuf, mode: SettlementLaneMode) -> Self {
        Self {
            signals_path,
            mode,
            delivery_index: CsvDeliveryIndex::default(),
        }
    }
}

impl SettlementAdapter for CrossMarketProbabilitySettlementAdapter {
    fn lane(&self) -> SettlementLane {
        SettlementLane::CrossMarketProbability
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
        let payload: PendingGuidanceSample = serde_json::from_value(task.payload_json.clone())
            .context("invalid cross-market settlement payload")?;
        Ok(serde_json::to_value(resolve_cross_market_payload(
            &payload, evidence,
        )?)?)
    }

    fn deliver(&mut self, result: &StoredSettlementResult) -> anyhow::Result<DeliveryReceipt> {
        let result: CrossMarketProbabilityAdapterResult =
            serde_json::from_value(result.result_json.clone())
                .context("invalid cross-market settlement result")?;
        if self.mode == SettlementLaneMode::Shadow {
            return Ok(DeliveryReceipt {
                already_present: false,
                notification: None,
            });
        }
        ensure!(
            self.mode == SettlementLaneMode::Kernel,
            "cross-market adapter cannot deliver official output in legacy mode"
        );
        let event_cluster_id = result
            .fields
            .get(2)
            .context("cross-market result is missing event cluster id")?
            .clone();
        let already_present = self.delivery_index.contains(
            &self.signals_path,
            &["event_cluster_id"],
            &event_cluster_id,
        )?;
        if !already_present {
            append_csv_row(
                &self.signals_path,
                SIGNAL_HEADER,
                &result.fields,
                CsvHeaderPolicy::RotateTimestampedLegacyExtensionOnMismatch,
            )?;
            self.delivery_index.insert(event_cluster_id);
        }
        Ok(DeliveryReceipt {
            already_present,
            notification: (!already_present).then_some(result.notification),
        })
    }
}
