use std::path::PathBuf;

use anyhow::{Context, ensure};
use serde::{Deserialize, Serialize};

use super::{
    csv_writer::{CsvHeaderPolicy, append_csv_row},
    display::{cn_direction, format_local_time, format_local_time_ms},
    paper::{
        PendingAlphaPaperSettlement, alpha_paper_excursion, alpha_paper_outcome,
        classify_alpha_paper_loss, format_alpha_paper_terminal_settlement,
        update_alpha_paper_excursion,
    },
    paper_csv::{
        ALPHA_PAPER_CSV_HEADER, AlphaPaperSettlementCsvRow, alpha_paper_settlement_fields,
    },
    settlement_reconciliation::{CsvDeliveryIndex, load_csv_max_usize_pair},
};
use crate::{
    config::{SettlementLane, SettlementLaneMode},
    event_contract::SETTLEMENT_PRICE_PROTOCOL,
    settlement::{
        DeliveryReceipt, SettlementAdapter, SettlementCompatibilityContract, SettlementEvidence,
        SettlementId, SettlementTaskDraft, StoredSettlementResult, StoredSettlementTask,
    },
};

pub(super) const ADAPTER_VERSION: &str = "alpha_paper_adapter.v1";
pub(super) const PAYLOAD_VERSION: &str = "alpha_paper_payload.v1";
pub(super) const RESULT_VERSION: &str = "alpha_paper_result.v1";

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(super) struct AlphaPaperAdapterResult {
    pub row: AlphaPaperSettlementCsvRow,
    pub compatibility: SettlementCompatibilityContract,
    pub max_lag_ms: i64,
}

pub(super) fn task_draft(
    payload: &PendingAlphaPaperSettlement,
    max_lag_ms: i64,
) -> anyhow::Result<SettlementTaskDraft> {
    let settlement_id = SettlementId::new(SettlementLane::AlphaPaper, &payload.signal_id)?;
    Ok(SettlementTaskDraft {
        trace_id: format!("alpha-paper:{}", payload.signal_id),
        settlement_id,
        lane: SettlementLane::AlphaPaper,
        adapter_version: ADAPTER_VERSION.into(),
        payload_version: PAYLOAD_VERSION.into(),
        payload_json: serde_json::to_value(payload)?,
        target_ts_ms: payload.settle_due_ts,
        max_lag_ms,
        price_protocol: SETTLEMENT_PRICE_PROTOCOL.into(),
        track_extrema: true,
    })
}

pub(super) fn resolve_alpha_paper_payload(
    payload: &PendingAlphaPaperSettlement,
    evidence: &SettlementEvidence,
    max_lag_ms: i64,
) -> anyhow::Result<AlphaPaperAdapterResult> {
    let expected_id = SettlementId::new(SettlementLane::AlphaPaper, &payload.signal_id)?;
    ensure!(
        evidence.settlement_id == expected_id,
        "alpha paper evidence does not match payload"
    );
    ensure!(
        evidence.target_ts_ms == payload.settle_due_ts,
        "alpha paper evidence target does not match payload"
    );
    let mut sample = payload.clone();
    for (price, ts_ms) in [
        (evidence.high_price, evidence.high_ts_ms),
        (evidence.low_price, evidence.low_ts_ms),
        (Some(evidence.price), Some(evidence.actual_ts_ms)),
    ] {
        if let (Some(price), Some(ts_ms)) = (price, ts_ms) {
            update_alpha_paper_excursion(&mut sample, price, ts_ms);
        }
    }
    let outcome = alpha_paper_outcome(sample.direction, sample.entry_price, evidence.price);
    let excursion = alpha_paper_excursion(&sample);
    let loss_category = if evidence.timely {
        classify_alpha_paper_loss(&outcome, &sample, excursion.mfe_bps, excursion.mae_bps)
    } else {
        "settlement_late".into()
    };
    let row = AlphaPaperSettlementCsvRow {
        signal_id: sample.signal_id.clone(),
        settlement_price_protocol: SETTLEMENT_PRICE_PROTOCOL.into(),
        signal_time: format_local_time_ms(sample.signal_ts),
        settle_time: format_local_time_ms(evidence.actual_ts_ms),
        target_settle_time: format_local_time_ms(sample.settle_due_ts),
        settlement_lag_ms: evidence.lag_ms,
        timely: evidence.timely,
        alpha: sample.alpha_label.clone(),
        direction: cn_direction(sample.direction).into(),
        grade: sample.grade.label().into(),
        score: sample.score,
        entry_price_source: sample.entry_price_source.clone(),
        settle_price_source: evidence.source.clone(),
        entry_price: sample.entry_price,
        settle_price: evidence.price,
        best_price: sample.best_price,
        worst_price: sample.worst_price,
        return_bps: outcome.return_bps,
        mfe_bps: excursion.mfe_bps,
        mae_bps: excursion.mae_bps,
        time_to_mfe_sec: excursion.time_to_mfe_sec,
        time_to_mae_sec: excursion.time_to_mae_sec,
        outcome: if evidence.timely {
            outcome.label.into()
        } else {
            "INVALID_LATE".into()
        },
        event_result_r: evidence.timely.then_some(outcome.event_result_r),
        win: evidence.timely.then_some(outcome.win),
        loss_category,
        market_regime_label: sample.market_regime_label.clone(),
        market_regime_confidence: sample.market_regime_confidence,
        market_regime_direction: sample.market_regime_direction.clone(),
        scan_minute: sample.scan_minute,
        expectancy_r: sample.expectancy_r,
        win_rate_at_signal: sample.win_rate,
        expectancy_source: sample.expectancy_source.clone(),
        kline_time: format_local_time_ms(sample.kline_ts),
        liquidity_time: sample
            .liquidity_generated_at
            .map(format_local_time)
            .unwrap_or_else(|| "-".into()),
        liquidity_age_ms_at_signal: sample.liquidity_age_ms_at_signal,
        period: sample.period.clone(),
        period_start_time: format_local_time_ms(sample.signal_ts),
        period_end_time: format_local_time_ms(sample.settle_due_ts),
        entry_reason: sample.entry_reason.clone(),
        decision_reasons: sample.decision_reasons.clone(),
        signal_reasons: sample.signal_reasons.clone(),
        alpha_blockers: sample.alpha_blockers.clone(),
        liquidity_confirmed: sample.liquidity_confirmed,
        liquidity_blockers: sample.liquidity_blockers.clone(),
        data_health: sample.data_health.clone(),
        kline_structure: sample.kline_structure.clone(),
        kline_quality_score: sample.kline_quality_score,
        kline_position_in_range: sample.kline_position_in_range,
        supertrend_1m: sample.supertrend_1m.clone(),
        supertrend_5m: sample.supertrend_5m.clone(),
        pullback_summary: sample.pullback_summary.clone(),
        liquidity_summary: sample.liquidity_summary.clone(),
        feature_snapshot_json: sample.feature_snapshot_json.clone(),
        alpha_candidates_json: sample.alpha_candidates_json.clone(),
        liquidity_snapshot_json: sample.liquidity_snapshot_json.clone(),
        cumulative_samples: 0,
        cumulative_wins: 0,
        cumulative_win_rate: 0.0,
    };
    Ok(AlphaPaperAdapterResult {
        compatibility: SettlementCompatibilityContract {
            settlement_id: expected_id,
            price: evidence.price,
            outcome: row.outcome.clone(),
            lag_ms: evidence.lag_ms,
            mfe_bps: Some(excursion.mfe_bps),
            mae_bps: Some(excursion.mae_bps),
        },
        row,
        max_lag_ms,
    })
}

pub(super) fn materialize_alpha_paper_row(
    result: &AlphaPaperAdapterResult,
    current_wins: usize,
    current_settled: usize,
) -> AlphaPaperSettlementCsvRow {
    let mut row = result.row.clone();
    row.cumulative_samples = current_settled + usize::from(row.timely);
    row.cumulative_wins = current_wins + usize::from(row.timely && row.win == Some(true));
    row.cumulative_win_rate = if row.cumulative_samples == 0 {
        0.0
    } else {
        row.cumulative_wins as f64 / row.cumulative_samples as f64
    };
    row
}

pub(super) struct AlphaPaperSettlementAdapter {
    path: PathBuf,
    slo_dir: PathBuf,
    retention: crate::storage::StorageRetention,
    mode: SettlementLaneMode,
    settled: usize,
    wins: usize,
    delivery_index: CsvDeliveryIndex,
}

impl AlphaPaperSettlementAdapter {
    pub(super) fn new(config: &crate::config::Config, mode: SettlementLaneMode) -> Self {
        let (settled, wins) = load_alpha_paper_counters(config);
        Self {
            path: config.alert.alpha_paper_settlement_csv_path.clone().into(),
            slo_dir: config.slo.artifacts_dir.clone().into(),
            retention: crate::storage::StorageRetention {
                max_file_bytes: config.storage.max_file_bytes,
                max_archives: config.storage.max_archives,
            },
            mode,
            settled,
            wins,
            delivery_index: CsvDeliveryIndex::default(),
        }
    }
}

pub(super) fn load_alpha_paper_counters(config: &crate::config::Config) -> (usize, usize) {
    let path = std::path::Path::new(&config.alert.alpha_paper_settlement_csv_path);
    load_csv_max_usize_pair(path, "cumulative_samples", "cumulative_wins").unwrap_or_else(|error| {
        tracing::warn!(
            "failed to restore alpha paper cumulative counters from {}: {error:#}",
            path.display()
        );
        (0, 0)
    })
}

impl SettlementAdapter for AlphaPaperSettlementAdapter {
    fn lane(&self) -> SettlementLane {
        SettlementLane::AlphaPaper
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
        let payload: PendingAlphaPaperSettlement =
            serde_json::from_value(task.payload_json.clone())
                .context("invalid alpha paper settlement payload")?;
        Ok(serde_json::to_value(resolve_alpha_paper_payload(
            &payload,
            evidence,
            task.max_lag_ms,
        )?)?)
    }

    fn deliver(&mut self, result: &StoredSettlementResult) -> anyhow::Result<DeliveryReceipt> {
        let result: AlphaPaperAdapterResult = serde_json::from_value(result.result_json.clone())
            .context("invalid alpha paper settlement result")?;
        if self.mode == SettlementLaneMode::Shadow {
            return Ok(DeliveryReceipt {
                already_present: false,
                notification: None,
            });
        }
        ensure!(
            self.mode == SettlementLaneMode::Kernel,
            "alpha paper adapter cannot deliver official output in legacy mode"
        );
        let signal_id = result.row.signal_id.clone();
        let already_present =
            self.delivery_index
                .contains(&self.path, &["signal_id"], &signal_id)?;
        if already_present {
            return Ok(DeliveryReceipt {
                already_present: true,
                notification: None,
            });
        }
        let row = materialize_alpha_paper_row(&result, self.wins, self.settled);
        crate::storage::rotate_compressed_if_needed(&self.path, self.retention)?;
        append_csv_row(
            &self.path,
            ALPHA_PAPER_CSV_HEADER,
            &alpha_paper_settlement_fields(&row),
            CsvHeaderPolicy::RotateTimestampedLegacyExtensionOnMismatch,
        )?;
        self.delivery_index.insert(signal_id);
        self.settled = row.cumulative_samples;
        self.wins = row.cumulative_wins;
        if !row.timely {
            crate::slo::append_feed_observation_jsonl(
                &self.slo_dir,
                "alpha_paper_markout_timeliness",
                crate::slo::FeedObservation::dropped(1),
            )?;
        }
        let notification = if row.timely {
            format_alpha_paper_terminal_settlement(
                &row.alpha,
                &row.direction,
                &row.outcome,
                row.entry_price,
                row.settle_price,
                row.return_bps,
                row.mfe_bps,
                row.mae_bps,
                &row.loss_category,
                row.cumulative_wins,
                row.cumulative_samples,
                row.cumulative_win_rate,
                &row.settle_time,
            )
        } else {
            format!(
                "[纸面作废] {} | {} {} | 结算延迟={}ms > {}ms | 不计胜率/EV",
                row.settle_time, row.alpha, row.direction, row.settlement_lag_ms, result.max_lag_ms
            )
        };
        Ok(DeliveryReceipt {
            already_present: false,
            notification: Some(notification),
        })
    }
}
