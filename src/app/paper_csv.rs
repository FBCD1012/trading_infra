use std::{
    fs::{File, OpenOptions},
    io::{BufRead, BufReader, Write},
    path::PathBuf,
};

use anyhow::Context;
use chrono::Utc;
use tracing::warn;

#[derive(Debug, Clone)]
pub(super) struct AlphaPaperSettlementCsvRow {
    pub(super) signal_time: String,
    pub(super) settle_time: String,
    pub(super) alpha: String,
    pub(super) direction: String,
    pub(super) grade: String,
    pub(super) score: u32,
    pub(super) entry_price: f64,
    pub(super) settle_price: f64,
    pub(super) return_bps: f64,
    pub(super) outcome: String,
    pub(super) win: bool,
    pub(super) scan_minute: u32,
    pub(super) expectancy_r: f64,
    pub(super) win_rate_at_signal: f64,
    pub(super) risk_bps: f64,
    pub(super) payout_r: f64,
    pub(super) max_hold_minutes: usize,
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

pub(super) fn append_alpha_paper_settlement_csv(
    path: PathBuf,
    row: &AlphaPaperSettlementCsvRow,
) -> anyhow::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .with_context(|| format!("failed to create {}", parent.display()))?;
    }
    ensure_alpha_paper_csv_schema(&path)?;
    let needs_header = path.metadata().map(|meta| meta.len() == 0).unwrap_or(true);
    let mut file = OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
        .with_context(|| format!("failed to open {}", path.display()))?;
    if needs_header {
        writeln!(file, "{ALPHA_PAPER_CSV_HEADER}")?;
    }
    let fields = vec![
        row.signal_time.clone(),
        row.settle_time.clone(),
        row.alpha.clone(),
        row.direction.clone(),
        row.grade.clone(),
        row.score.to_string(),
        format!("{:.2}", row.entry_price),
        format!("{:.2}", row.settle_price),
        format!("{:.4}", row.return_bps),
        row.outcome.clone(),
        row.win.to_string(),
        row.scan_minute.to_string(),
        format!("{:.6}", row.expectancy_r),
        format!("{:.6}", row.win_rate_at_signal),
        format!("{:.2}", row.risk_bps),
        format!("{:.2}", row.payout_r),
        row.max_hold_minutes.to_string(),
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
    ];
    writeln!(
        file,
        "{}",
        fields
            .iter()
            .map(|field| csv_escape(field))
            .collect::<Vec<_>>()
            .join(",")
    )?;
    Ok(())
}

const ALPHA_PAPER_CSV_HEADER: &str = "signal_time,settle_time,alpha,direction,grade,score,entry_price,settle_price,return_bps,outcome,win,scan_minute,expectancy_r,win_rate_at_signal,risk_bps,payout_r,max_hold_minutes,kline_time,liquidity_time,liquidity_age_ms_at_signal,period,period_start_time,period_end_time,entry_reason,decision_reasons,signal_reasons,alpha_blockers,liquidity_confirmed,liquidity_blockers,data_health,kline_structure,kline_quality_score,kline_position_in_range,supertrend_1m,supertrend_5m,pullback_summary,liquidity_summary,feature_snapshot_json,alpha_candidates_json,liquidity_snapshot_json,cumulative_samples,cumulative_wins,cumulative_win_rate";

fn ensure_alpha_paper_csv_schema(path: &PathBuf) -> anyhow::Result<()> {
    if !path.exists() || path.metadata().map(|meta| meta.len() == 0).unwrap_or(true) {
        return Ok(());
    }
    let file = File::open(path).with_context(|| format!("failed to open {}", path.display()))?;
    let mut reader = BufReader::new(file);
    let mut first_line = String::new();
    reader.read_line(&mut first_line)?;
    let first_line = first_line.trim_end_matches(['\r', '\n']);
    if first_line == ALPHA_PAPER_CSV_HEADER {
        return Ok(());
    }

    let legacy_path =
        path.with_extension(format!("legacy.{}.csv", Utc::now().format("%Y%m%d%H%M%S")));
    std::fs::rename(path, &legacy_path).with_context(|| {
        format!(
            "failed to rotate incompatible alpha paper csv {} to {}",
            path.display(),
            legacy_path.display()
        )
    })?;
    warn!(
        "rotated incompatible alpha paper csv to {} before writing detailed schema",
        legacy_path.display()
    );
    Ok(())
}

fn csv_escape(value: &str) -> String {
    if value.contains(',') || value.contains('"') || value.contains('\n') {
        format!("\"{}\"", value.replace('"', "\"\""))
    } else {
        value.to_string()
    }
}
