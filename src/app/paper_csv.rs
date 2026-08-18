use serde::{Deserialize, Serialize};

#[cfg(test)]
use std::path::PathBuf;
#[cfg(test)]
use trading_infra::storage::managed_csv::{CsvHeaderPolicy, append_csv_row, prepare_csv_header};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(super) struct AlphaPaperSettlementCsvRow {
    pub(super) signal_id: String,
    pub(super) settlement_price_protocol: String,
    pub(super) signal_time: String,
    pub(super) settle_time: String,
    pub(super) target_settle_time: String,
    pub(super) settlement_lag_ms: i64,
    pub(super) timely: bool,
    pub(super) alpha: String,
    pub(super) direction: String,
    pub(super) grade: String,
    pub(super) score: u32,
    pub(super) entry_price_source: String,
    pub(super) settle_price_source: String,
    pub(super) entry_price: f64,
    pub(super) settle_price: f64,
    pub(super) best_price: f64,
    pub(super) worst_price: f64,
    pub(super) return_bps: f64,
    pub(super) mfe_bps: f64,
    pub(super) mae_bps: f64,
    pub(super) time_to_mfe_sec: Option<i64>,
    pub(super) time_to_mae_sec: Option<i64>,
    pub(super) outcome: String,
    pub(super) event_result_r: Option<f64>,
    pub(super) win: Option<bool>,
    pub(super) loss_category: String,
    pub(super) market_regime_label: String,
    pub(super) market_regime_confidence: u32,
    pub(super) market_regime_direction: String,
    pub(super) scan_minute: u32,
    pub(super) expectancy_r: f64,
    pub(super) win_rate_at_signal: f64,
    pub(super) expectancy_source: String,
    pub(super) kline_time: String,
    pub(super) liquidity_time: String,
    pub(super) liquidity_age_ms_at_signal: Option<i64>,
    pub(super) period: String,
    pub(super) period_start_time: String,
    pub(super) period_end_time: String,
    pub(super) entry_reason: String,
    pub(super) decision_reasons: String,
    pub(super) signal_reasons: String,
    pub(super) alpha_blockers: String,
    pub(super) liquidity_confirmed: bool,
    pub(super) liquidity_blockers: String,
    pub(super) data_health: String,
    pub(super) kline_structure: String,
    pub(super) kline_quality_score: u32,
    pub(super) kline_position_in_range: Option<f64>,
    pub(super) supertrend_1m: String,
    pub(super) supertrend_5m: String,
    pub(super) pullback_summary: String,
    pub(super) liquidity_summary: String,
    pub(super) feature_snapshot_json: String,
    pub(super) alpha_candidates_json: String,
    pub(super) liquidity_snapshot_json: String,
    pub(super) cumulative_samples: usize,
    pub(super) cumulative_wins: usize,
    pub(super) cumulative_win_rate: f64,
}

#[cfg(test)]
pub(super) fn append_alpha_paper_settlement_csv(
    path: PathBuf,
    row: &AlphaPaperSettlementCsvRow,
) -> anyhow::Result<()> {
    let fields = alpha_paper_settlement_fields(row);
    append_csv_row(
        path,
        ALPHA_PAPER_CSV_HEADER,
        &fields,
        CsvHeaderPolicy::RotateTimestampedLegacyExtensionOnMismatch,
    )
}

pub(super) fn alpha_paper_settlement_fields(row: &AlphaPaperSettlementCsvRow) -> Vec<String> {
    vec![
        row.signal_id.clone(),
        row.settlement_price_protocol.clone(),
        row.signal_time.clone(),
        row.settle_time.clone(),
        row.target_settle_time.clone(),
        row.settlement_lag_ms.to_string(),
        row.timely.to_string(),
        row.alpha.clone(),
        row.direction.clone(),
        row.grade.clone(),
        row.score.to_string(),
        row.entry_price_source.clone(),
        row.settle_price_source.clone(),
        format!("{:.2}", row.entry_price),
        format!("{:.2}", row.settle_price),
        format!("{:.2}", row.best_price),
        format!("{:.2}", row.worst_price),
        format!("{:.4}", row.return_bps),
        format!("{:.4}", row.mfe_bps),
        format!("{:.4}", row.mae_bps),
        row.time_to_mfe_sec
            .map(|value| value.to_string())
            .unwrap_or_default(),
        row.time_to_mae_sec
            .map(|value| value.to_string())
            .unwrap_or_default(),
        row.outcome.clone(),
        row.event_result_r
            .map(|value| format!("{value:.6}"))
            .unwrap_or_default(),
        row.win.map(|value| value.to_string()).unwrap_or_default(),
        row.loss_category.clone(),
        row.market_regime_label.clone(),
        row.market_regime_confidence.to_string(),
        row.market_regime_direction.clone(),
        row.scan_minute.to_string(),
        format!("{:.6}", row.expectancy_r),
        format!("{:.6}", row.win_rate_at_signal),
        row.expectancy_source.clone(),
        row.kline_time.clone(),
        row.liquidity_time.clone(),
        row.liquidity_age_ms_at_signal
            .map(|age| age.to_string())
            .unwrap_or_default(),
        row.period.clone(),
        row.period_start_time.clone(),
        row.period_end_time.clone(),
        row.entry_reason.clone(),
        row.decision_reasons.clone(),
        row.signal_reasons.clone(),
        row.alpha_blockers.clone(),
        row.liquidity_confirmed.to_string(),
        row.liquidity_blockers.clone(),
        row.data_health.clone(),
        row.kline_structure.clone(),
        row.kline_quality_score.to_string(),
        row.kline_position_in_range
            .map(|value| format!("{value:.6}"))
            .unwrap_or_default(),
        row.supertrend_1m.clone(),
        row.supertrend_5m.clone(),
        row.pullback_summary.clone(),
        row.liquidity_summary.clone(),
        row.feature_snapshot_json.clone(),
        row.alpha_candidates_json.clone(),
        row.liquidity_snapshot_json.clone(),
        row.cumulative_samples.to_string(),
        row.cumulative_wins.to_string(),
        format!("{:.6}", row.cumulative_win_rate),
    ]
}

#[cfg(test)]
pub(super) fn prepare_alpha_paper_settlement_csv(path: PathBuf) -> anyhow::Result<()> {
    prepare_csv_header(
        path,
        ALPHA_PAPER_CSV_HEADER,
        CsvHeaderPolicy::RotateTimestampedLegacyExtensionOnMismatch,
    )
}

pub(super) const ALPHA_PAPER_CSV_HEADER: &str = "signal_id,settlement_price_protocol,signal_time,settle_time,target_settle_time,settlement_lag_ms,timely,alpha,direction,grade,score,entry_price_source,settle_price_source,entry_price,settle_price,best_price,worst_price,return_bps,mfe_bps,mae_bps,time_to_mfe_sec,time_to_mae_sec,outcome,event_result_r,win,loss_category,market_regime_label,market_regime_confidence,market_regime_direction,scan_minute,expectancy_r,win_rate_at_signal,expectancy_source,kline_time,liquidity_time,liquidity_age_ms_at_signal,period,period_start_time,period_end_time,entry_reason,decision_reasons,signal_reasons,alpha_blockers,liquidity_confirmed,liquidity_blockers,data_health,kline_structure,kline_quality_score,kline_position_in_range,supertrend_1m,supertrend_5m,pullback_summary,liquidity_summary,feature_snapshot_json,alpha_candidates_json,liquidity_snapshot_json,cumulative_samples,cumulative_wins,cumulative_win_rate";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paper_schema_versions_expectancy_semantics() {
        assert!(ALPHA_PAPER_CSV_HEADER.contains("expectancy_source"));
        assert!(ALPHA_PAPER_CSV_HEADER.contains("settlement_lag_ms,timely"));
        assert!(ALPHA_PAPER_CSV_HEADER.contains("entry_price_source,settle_price_source"));
        assert!(ALPHA_PAPER_CSV_HEADER.starts_with("signal_id,settlement_price_protocol,"));
        for removed in ["mfe_r", "mae_r", "risk_bps", "payout_r", "max_hold_minutes"] {
            assert!(
                !ALPHA_PAPER_CSV_HEADER
                    .split(',')
                    .any(|column| column == removed),
                "legacy TP/SL paper column remained: {removed}"
            );
        }
    }
}
