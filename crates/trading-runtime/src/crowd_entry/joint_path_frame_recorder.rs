use std::{
    collections::HashSet,
    fs::File,
    io::{BufRead, BufReader},
    path::{Path, PathBuf},
};

use crate::crowd_entry::joint_path::JointMarketFrameV1;
use trading_infra::storage::managed_csv::{CsvHeaderPolicy, append_csv_row, initialize_csv};

pub const JOINT_PATH_FRAME_CSV_HEADER: &str = "schema_version,sequence_id,frame_index,end_ts_ms,mid_price,log_return_5s,return_10s,return_30s,return_60s,aggressive_buy_qty,aggressive_sell_qty,trade_qty,cvd_60s,flow_imbalance,flow_state,flow_decay_score,cvd_trend,bid_depth_near,ask_depth_near,depth_pressure,spread_bps,order_book_age_ms,realized_volatility,jump_score,data_quality,open_interest,open_interest_change,liquidation_buy_qty,liquidation_sell_qty,depth_behavior_observed_at_ms,depth_behavior_window_secs,bid_pulling_share,ask_pulling_share,bid_refill_share,ask_refill_share,cancel_to_execute_log_ratio,add_to_cancel_log_ratio,execution_share,bid_add_then_cancel_share,ask_add_then_cancel_share,bid_cancel_then_refill_share,ask_cancel_then_refill_share,max_churn_score,max_vacuum_score,rapid_execution,suspected_spoof_liquidity";

#[derive(Debug)]
pub struct JointPathFrameRecorder {
    path: PathBuf,
    delivered_slots: HashSet<i64>,
}

impl JointPathFrameRecorder {
    pub fn open(path: impl AsRef<Path>) -> anyhow::Result<Self> {
        let path = path.as_ref().to_path_buf();
        initialize_csv(
            &path,
            JOINT_PATH_FRAME_CSV_HEADER,
            CsvHeaderPolicy::RotateTimestampedLegacyExtensionOnMismatch,
        )?;
        Ok(Self {
            delivered_slots: load_slots(&path)?,
            path,
        })
    }

    pub fn append(&mut self, frame: &JointMarketFrameV1) -> anyhow::Result<bool> {
        frame.validate()?;
        let slot = frame.end_ts_ms.div_euclid(5_000);
        if self.delivered_slots.contains(&slot) {
            return Ok(false);
        }
        append_csv_row(
            &self.path,
            JOINT_PATH_FRAME_CSV_HEADER,
            &frame_fields(frame),
            CsvHeaderPolicy::RotateTimestampedLegacyExtensionOnMismatch,
        )?;
        self.delivered_slots.insert(slot);
        Ok(true)
    }
}

fn frame_fields(frame: &JointMarketFrameV1) -> Vec<String> {
    let behavior = frame.depth_behavior.as_ref();
    vec![
        frame.schema_version.clone(),
        frame.sequence_id.clone(),
        frame.frame_index.to_string(),
        frame.end_ts_ms.to_string(),
        frame.mid_price.to_string(),
        frame.log_return_5s.to_string(),
        frame.return_10s.to_string(),
        frame.return_30s.to_string(),
        frame.return_60s.to_string(),
        optional(frame.aggressive_buy_qty),
        optional(frame.aggressive_sell_qty),
        optional(frame.trade_qty),
        frame.cvd_60s.to_string(),
        optional(frame.flow_imbalance),
        frame.flow_state.clone(),
        frame.flow_decay_score.to_string(),
        frame.cvd_trend.clone(),
        optional(frame.bid_depth_near),
        optional(frame.ask_depth_near),
        frame.depth_pressure.to_string(),
        optional(frame.spread_bps),
        frame.order_book_age_ms.to_string(),
        frame.realized_volatility.to_string(),
        frame.jump_score.to_string(),
        frame.data_quality.to_string(),
        optional(frame.open_interest),
        optional(frame.open_interest_change),
        optional(frame.liquidation_buy_qty),
        optional(frame.liquidation_sell_qty),
        behavior
            .map(|value| value.observed_at_ms.to_string())
            .unwrap_or_default(),
        behavior
            .map(|value| value.source_window_secs.to_string())
            .unwrap_or_default(),
        behavior
            .map(|value| value.bid_pulling_share.to_string())
            .unwrap_or_default(),
        behavior
            .map(|value| value.ask_pulling_share.to_string())
            .unwrap_or_default(),
        behavior
            .map(|value| value.bid_refill_share.to_string())
            .unwrap_or_default(),
        behavior
            .map(|value| value.ask_refill_share.to_string())
            .unwrap_or_default(),
        behavior
            .map(|value| value.cancel_to_execute_log_ratio.to_string())
            .unwrap_or_default(),
        behavior
            .map(|value| value.add_to_cancel_log_ratio.to_string())
            .unwrap_or_default(),
        behavior
            .map(|value| value.execution_share.to_string())
            .unwrap_or_default(),
        behavior
            .map(|value| value.bid_add_then_cancel_share.to_string())
            .unwrap_or_default(),
        behavior
            .map(|value| value.ask_add_then_cancel_share.to_string())
            .unwrap_or_default(),
        behavior
            .map(|value| value.bid_cancel_then_refill_share.to_string())
            .unwrap_or_default(),
        behavior
            .map(|value| value.ask_cancel_then_refill_share.to_string())
            .unwrap_or_default(),
        behavior
            .map(|value| value.max_churn_score.to_string())
            .unwrap_or_default(),
        behavior
            .map(|value| value.max_vacuum_score.to_string())
            .unwrap_or_default(),
        behavior
            .map(|value| value.rapid_execution.to_string())
            .unwrap_or_default(),
        behavior
            .map(|value| value.suspected_spoof_liquidity.to_string())
            .unwrap_or_default(),
    ]
}

fn optional(value: Option<f64>) -> String {
    value.map(|value| value.to_string()).unwrap_or_default()
}

fn load_slots(path: &Path) -> anyhow::Result<HashSet<i64>> {
    let file = File::open(path)?;
    let mut lines = BufReader::new(file).lines();
    let Some(header) = lines.next().transpose()? else {
        return Ok(HashSet::new());
    };
    let headers = trading_infra::storage::csv::parse_line(&header);
    let Some(index) = headers.iter().position(|field| field == "end_ts_ms") else {
        return Ok(HashSet::new());
    };
    let mut slots = HashSet::new();
    for line in lines {
        let fields = trading_infra::storage::csv::parse_line(&line?);
        if let Some(timestamp) = fields
            .get(index)
            .and_then(|value| value.parse::<i64>().ok())
        {
            slots.insert(timestamp.div_euclid(5_000));
        }
    }
    Ok(slots)
}
