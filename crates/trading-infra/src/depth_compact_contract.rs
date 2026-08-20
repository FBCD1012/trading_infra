use serde::{Deserialize, Serialize};

pub const DEPTH_COMPACT_SCHEMA_V1: &str = "depth_compact_second.v1";

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct DepthCompactSecondV1 {
    pub schema_version: String,
    pub symbol: String,
    pub bucket_start_ms: i64,
    pub bucket_end_ms: i64,
    pub last_exchange_event_time_ms: Option<i64>,
    pub last_received_time_ms: i64,
    pub input_row_count: u64,
    pub distinct_update_count: u64,
    pub bid_add_qty: f64,
    pub ask_add_qty: f64,
    pub bid_cancel_qty: f64,
    pub ask_cancel_qty: f64,
    pub bid_execute_qty: f64,
    pub ask_execute_qty: f64,
    pub bid_pulling_count: u64,
    pub ask_pulling_count: u64,
    pub bid_refill_count: u64,
    pub ask_refill_count: u64,
    pub bid_add_then_cancel_qty: f64,
    pub ask_add_then_cancel_qty: f64,
    pub bid_cancel_then_refill_qty: f64,
    pub ask_cancel_then_refill_qty: f64,
    pub cancel_to_execute_ratio: Option<f64>,
    pub cancel_asymmetry: Option<f64>,
    pub max_churn_score: f64,
    pub max_vacuum_score: f64,
    pub rapid_execution_count: u64,
    pub suspected_spoof_count: u64,
    pub late_source_row_count: u64,
    pub dropped_source_row_count: u64,
    pub data_quality_flags: Vec<String>,
}
