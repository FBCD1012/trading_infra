use anyhow::ensure;
use serde::{Deserialize, Serialize};

pub const PATH_STRUCTURE_RAW_SCHEMA_V2: &str = "ten_minute_path_structure_raw.v2";
const TEN_MINUTES_MS: i64 = 600_000;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PathStructureRawObservationV2 {
    pub schema_version: String,
    pub event_id: String,
    pub symbol: String,
    pub window_start_ms: i64,
    pub target_settlement_ms: i64,
    pub observation_time_ms: i64,
    pub strike_price: f64,
    pub source_as_of_ms: i64,
    pub source_age_ms: i64,
    pub source_sequence_continuous: bool,
    pub config_hash: String,
    pub actionable: bool,
}

impl PathStructureRawObservationV2 {
    pub fn validate(&self) -> anyhow::Result<()> {
        ensure!(
            self.schema_version == PATH_STRUCTURE_RAW_SCHEMA_V2
                && !self.event_id.trim().is_empty()
                && !self.symbol.trim().is_empty()
                && self.window_start_ms >= 0
                && self.target_settlement_ms == self.window_start_ms + TEN_MINUTES_MS
                && self.observation_time_ms == self.window_start_ms
                && self.source_as_of_ms <= self.observation_time_ms
                && self.source_age_ms >= 0
                && self.strike_price.is_finite()
                && self.strike_price > 0.0
                && !self.config_hash.trim().is_empty()
                && !self.actionable,
            "invalid raw path structure observation"
        );
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PathStructureRawTrajectoryPointV2 {
    pub schema_version: String,
    pub event_id: String,
    pub window_start_ms: i64,
    pub target_settlement_ms: i64,
    pub second_ms: i64,
    pub as_of_ms: i64,
    pub reference_price: f64,
    pub signed_distance_to_strike_bps: f64,
    pub aggressive_buy_notional: f64,
    pub aggressive_sell_notional: f64,
    pub trade_count: usize,
    pub max_trade_notional: f64,
    pub source_age_ms: i64,
    pub sequence_continuous: bool,
    pub valid: bool,
    pub actionable: bool,
}

impl PathStructureRawTrajectoryPointV2 {
    pub fn validate(&self) -> anyhow::Result<()> {
        ensure!(
            self.schema_version == PATH_STRUCTURE_RAW_SCHEMA_V2
                && !self.event_id.trim().is_empty()
                && self.target_settlement_ms == self.window_start_ms + TEN_MINUTES_MS
                && self.second_ms >= self.window_start_ms
                && self.second_ms <= self.target_settlement_ms
                && self.as_of_ms <= self.second_ms
                && self.source_age_ms >= 0
                && self.reference_price.is_finite()
                && self.reference_price > 0.0
                && self.signed_distance_to_strike_bps.is_finite()
                && self.aggressive_buy_notional.is_finite()
                && self.aggressive_buy_notional >= 0.0
                && self.aggressive_sell_notional.is_finite()
                && self.aggressive_sell_notional >= 0.0
                && self.max_trade_notional.is_finite()
                && self.max_trade_notional >= 0.0
                && !self.actionable,
            "invalid raw path structure trajectory point"
        );
        Ok(())
    }
}
