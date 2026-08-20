use std::{fs::OpenOptions, io::Write, path::Path};

use trading_infra::storage::managed_csv::{CsvHeaderPolicy, append_csv_rows};

use super::{DepthBehaviorWindowRow, DepthDeltaTapeRow};

pub fn append_depth_delta_tape_csv(path: &Path, rows: &[DepthDeltaTapeRow]) -> anyhow::Result<()> {
    append_depth_delta_tape_csv_inner(path, rows)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DepthDeltaTapeRetention {
    pub max_bytes: u64,
    pub max_archives: usize,
}

pub fn append_depth_delta_tape_csv_with_retention(
    path: &Path,
    rows: &[DepthDeltaTapeRow],
    retention: DepthDeltaTapeRetention,
) -> anyhow::Result<()> {
    crate::storage::rotate_compressed_if_needed(
        path,
        crate::storage::StorageRetention {
            max_file_bytes: retention.max_bytes,
            max_archives: retention.max_archives,
        },
    )?;
    append_depth_delta_tape_csv_inner(path, rows)
}

fn append_depth_delta_tape_csv_inner(
    path: &Path,
    rows: &[DepthDeltaTapeRow],
) -> anyhow::Result<()> {
    if rows.is_empty() {
        return Ok(());
    }
    trading_infra::storage::managed_csv::with_path_lock(path, || {
        append_depth_delta_tape_csv_unlocked(path, rows)
    })
}

fn append_depth_delta_tape_csv_unlocked(
    path: &Path,
    rows: &[DepthDeltaTapeRow],
) -> anyhow::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let needs_header = path.metadata().map(|meta| meta.len() == 0).unwrap_or(true);
    let mut file = OpenOptions::new().create(true).append(true).open(path)?;
    if needs_header {
        writeln!(
            file,
            "schema_version,observation_id,symbol,ts_ms,exchange_event_time_ms,transaction_time_ms,received_time_ms,first_update_id,final_update_id,previous_final_update_id,side,price,old_qty,new_qty,add_qty,cancel_qty_est,execute_qty_est,cancel_rate,add_rate,churn_score,vacuum_score,behavior"
        )?;
    }
    for row in rows {
        writeln!(
            file,
            "{},{},{},{},{},{},{},{},{},{},{:?},{:.2},{:.6},{:.6},{:.6},{:.6},{:.6},{:.6},{:.6},{:.6},{:.6},{}",
            row.schema_version,
            row.observation_id,
            row.symbol,
            row.ts_ms,
            row.exchange_event_time_ms
                .map(|value| value.to_string())
                .unwrap_or_default(),
            row.transaction_time_ms
                .map(|value| value.to_string())
                .unwrap_or_default(),
            row.received_time_ms,
            row.first_update_id,
            row.final_update_id,
            row.previous_final_update_id
                .map(|value| value.to_string())
                .unwrap_or_default(),
            row.side,
            row.price,
            row.old_qty,
            row.new_qty,
            row.add_qty,
            row.cancel_qty_est,
            row.execute_qty_est,
            row.cancel_rate,
            row.add_rate,
            row.churn_score,
            row.vacuum_score,
            row.behavior
        )?;
    }
    Ok(())
}

pub fn append_depth_behavior_window_csv(
    path: &Path,
    rows: &[DepthBehaviorWindowRow],
) -> anyhow::Result<()> {
    if rows.is_empty() {
        return Ok(());
    }
    let fields = rows
        .iter()
        .map(depth_behavior_window_fields)
        .collect::<Vec<_>>();
    append_csv_rows(
        path,
        DEPTH_BEHAVIOR_WINDOW_CSV_HEADER,
        &fields,
        CsvHeaderPolicy::RotateTimestampedLegacyExtensionOnMismatch,
    )
}

const DEPTH_BEHAVIOR_WINDOW_CSV_HEADER: &str = "window_start_ms,window_secs,row_count,bid_pulling_count,ask_pulling_count,bid_refill_count,ask_refill_count,execute_count,cancel_qty_est,add_qty,execute_qty_est,max_churn_score,max_vacuum_score,bid_add_then_cancel_qty,ask_add_then_cancel_qty,bid_cancel_then_refill_qty,ask_cancel_then_refill_qty,bid_add_then_cancel_share,ask_add_then_cancel_share,bid_cancel_then_refill_share,ask_cancel_then_refill_share";

fn depth_behavior_window_fields(row: &DepthBehaviorWindowRow) -> Vec<String> {
    vec![
        row.window_start_ms.to_string(),
        row.window_secs.to_string(),
        row.row_count.to_string(),
        row.bid_pulling_count.to_string(),
        row.ask_pulling_count.to_string(),
        row.bid_refill_count.to_string(),
        row.ask_refill_count.to_string(),
        row.execute_count.to_string(),
        format!("{:.6}", row.cancel_qty_est),
        format!("{:.6}", row.add_qty),
        format!("{:.6}", row.execute_qty_est),
        format!("{:.6}", row.max_churn_score),
        format!("{:.6}", row.max_vacuum_score),
        format!("{:.6}", row.bid_add_then_cancel_qty),
        format!("{:.6}", row.ask_add_then_cancel_qty),
        format!("{:.6}", row.bid_cancel_then_refill_qty),
        format!("{:.6}", row.ask_cancel_then_refill_qty),
        format!("{:.6}", row.bid_add_then_cancel_share),
        format!("{:.6}", row.ask_add_then_cancel_share),
        format!("{:.6}", row.bid_cancel_then_refill_share),
        format!("{:.6}", row.ask_cancel_then_refill_share),
    ]
}
