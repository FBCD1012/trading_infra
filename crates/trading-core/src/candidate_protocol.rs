use serde::{Deserialize, Serialize};

use crate::{
    event_contract::{SETTLEMENT_PRICE_PROTOCOL, STANDARD_LOSS_R, STANDARD_WIN_R},
    stable_hash::fnv1a64_hex,
};

const CANDIDATE_DATA_PROTOCOL_VERSION: &str = "ten-minute-data-protocol.v1";
const CONTEXT_SCHEMA_VERSION: &str = "ten_minute_pricing_context.v1";
const BASE_SCHEMA_VERSION: &str = "ten_minute_base.v1";
const ORDER_BOOK_SCHEMA_VERSION: &str = "ten_minute_orderbook.v1";
const CROSS_MARKET_SCHEMA_VERSION: &str = "ten_minute_cross_market.v1";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CandidateInputProtocol {
    pub sample_minutes: Vec<u32>,
    pub max_markout_lag_ms: i64,
    pub sample_capture_max_delay_ms: i64,
    pub settlement_price_protocol: String,
}

impl CandidateInputProtocol {
    pub fn new(
        sample_minutes: Vec<u32>,
        max_markout_lag_ms: i64,
        sample_capture_max_delay_ms: i64,
    ) -> Self {
        Self {
            sample_minutes,
            max_markout_lag_ms,
            sample_capture_max_delay_ms,
            settlement_price_protocol: SETTLEMENT_PRICE_PROTOCOL.to_string(),
        }
    }
}

pub fn candidate_protocol_hash(
    feature_version: &str,
    input_protocol: &CandidateInputProtocol,
) -> String {
    let value = serde_json::json!({
        "data_protocol_version": CANDIDATE_DATA_PROTOCOL_VERSION,
        "context_schema": CONTEXT_SCHEMA_VERSION,
        "base_schema": BASE_SCHEMA_VERSION,
        "order_book_schema": ORDER_BOOK_SCHEMA_VERSION,
        "cross_market_schema": CROSS_MARKET_SCHEMA_VERSION,
        "feature_version": feature_version,
        "payout_win_r": STANDARD_WIN_R,
        "payout_loss_r": STANDARD_LOSS_R,
        "sample_minutes": input_protocol.sample_minutes,
        "max_markout_lag_ms": input_protocol.max_markout_lag_ms,
        "sample_capture_max_delay_ms": input_protocol.sample_capture_max_delay_ms,
        "settlement_price_protocol": input_protocol.settlement_price_protocol,
    });
    fnv1a64_hex(value.to_string().as_bytes())
}
