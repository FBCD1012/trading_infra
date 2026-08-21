use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Candle {
    pub open_time: i64,
    pub close_time: i64,
    pub open: f64,
    pub high: f64,
    pub low: f64,
    pub close: f64,
    pub volume: f64,
    pub is_closed: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct OiPoint {
    pub ts: i64,
    pub open_interest: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct FundingPoint {
    pub ts: i64,
    pub funding_rate: f64,
}
