use anyhow::ensure;
use serde::{Deserialize, Serialize};

pub const JOINT_FRAME_SCHEMA_VERSION: &str = "crowd_entry_joint_frame.v3";
pub const JOINT_PATH_PROTOCOL_VERSION: &str = "crowd_entry_joint_path_mc.v6.2";

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct JointDepthBehaviorStateV1 {
    pub observed_at_ms: i64,
    pub source_window_secs: u64,
    pub bid_pulling_share: f64,
    pub ask_pulling_share: f64,
    pub bid_refill_share: f64,
    pub ask_refill_share: f64,
    pub cancel_to_execute_log_ratio: f64,
    pub add_to_cancel_log_ratio: f64,
    pub execution_share: f64,
    pub bid_add_then_cancel_share: f64,
    pub ask_add_then_cancel_share: f64,
    pub bid_cancel_then_refill_share: f64,
    pub ask_cancel_then_refill_share: f64,
    pub max_churn_score: f64,
    pub max_vacuum_score: f64,
    pub rapid_execution: bool,
    pub suspected_spoof_liquidity: bool,
}

impl JointDepthBehaviorStateV1 {
    fn validate(&self, frame_end_ts_ms: i64) -> anyhow::Result<()> {
        ensure!(
            self.observed_at_ms > 0,
            "depth behavior timestamp must be positive"
        );
        ensure!(
            self.observed_at_ms <= frame_end_ts_ms,
            "depth behavior timestamp is after frame cutoff"
        );
        ensure!(
            self.source_window_secs > 0,
            "depth behavior source window must be positive"
        );
        for (name, value) in [
            ("bid_pulling_share", self.bid_pulling_share),
            ("ask_pulling_share", self.ask_pulling_share),
            ("bid_refill_share", self.bid_refill_share),
            ("ask_refill_share", self.ask_refill_share),
            ("execution_share", self.execution_share),
            (
                "bid_add_then_cancel_share",
                self.bid_add_then_cancel_share,
            ),
            (
                "ask_add_then_cancel_share",
                self.ask_add_then_cancel_share,
            ),
            (
                "bid_cancel_then_refill_share",
                self.bid_cancel_then_refill_share,
            ),
            (
                "ask_cancel_then_refill_share",
                self.ask_cancel_then_refill_share,
            ),
        ] {
            ensure!(
                value.is_finite() && (0.0..=1.0).contains(&value),
                "{name} must be within [0, 1]"
            );
        }
        for (name, value) in [
            (
                "cancel_to_execute_log_ratio",
                self.cancel_to_execute_log_ratio,
            ),
            ("add_to_cancel_log_ratio", self.add_to_cancel_log_ratio),
            ("max_churn_score", self.max_churn_score),
            ("max_vacuum_score", self.max_vacuum_score),
        ] {
            ensure!(value.is_finite(), "{name} must be finite");
        }
        ensure!(
            self.max_churn_score >= 0.0 && self.max_vacuum_score >= 0.0,
            "depth behavior scores must be non-negative"
        );
        Ok(())
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct JointMarketFrameV1 {
    pub schema_version: String,
    pub sequence_id: String,
    pub frame_index: u64,
    pub end_ts_ms: i64,
    pub mid_price: f64,
    pub log_return_5s: f64,
    pub return_10s: f64,
    pub return_30s: f64,
    pub return_60s: f64,
    pub aggressive_buy_qty: Option<f64>,
    pub aggressive_sell_qty: Option<f64>,
    pub trade_qty: Option<f64>,
    pub cvd_60s: f64,
    pub flow_imbalance: Option<f64>,
    pub flow_state: String,
    pub flow_decay_score: f64,
    pub cvd_trend: String,
    pub bid_depth_near: Option<f64>,
    pub ask_depth_near: Option<f64>,
    pub depth_pressure: f64,
    pub spread_bps: Option<f64>,
    pub order_book_age_ms: i64,
    pub realized_volatility: f64,
    pub jump_score: f64,
    pub data_quality: f64,
    #[serde(default)]
    pub depth_behavior: Option<JointDepthBehaviorStateV1>,
    pub open_interest: Option<f64>,
    pub open_interest_change: Option<f64>,
    pub liquidation_buy_qty: Option<f64>,
    pub liquidation_sell_qty: Option<f64>,
}

impl JointMarketFrameV1 {
    pub fn validate(&self) -> anyhow::Result<()> {
        ensure!(
            self.schema_version == JOINT_FRAME_SCHEMA_VERSION,
            "unsupported joint frame schema {}",
            self.schema_version
        );
        ensure!(!self.sequence_id.trim().is_empty(), "sequence_id is empty");
        ensure!(self.end_ts_ms > 0, "end_ts_ms must be positive");
        ensure!(
            self.mid_price.is_finite() && self.mid_price > 0.0,
            "mid_price must be finite and positive"
        );

        for (name, value) in [
            ("log_return_5s", self.log_return_5s),
            ("return_10s", self.return_10s),
            ("return_30s", self.return_30s),
            ("return_60s", self.return_60s),
            ("cvd_60s", self.cvd_60s),
            ("flow_decay_score", self.flow_decay_score),
            ("depth_pressure", self.depth_pressure),
            ("jump_score", self.jump_score),
        ] {
            ensure!(value.is_finite(), "{name} must be finite");
        }

        for (name, value) in [("realized_volatility", self.realized_volatility)] {
            ensure!(
                value.is_finite() && value >= 0.0,
                "{name} must be finite and non-negative"
            );
        }

        ensure!(
            !self.flow_state.trim().is_empty(),
            "flow_state must not be empty"
        );
        ensure!(
            (-1.0..=1.0).contains(&self.flow_decay_score),
            "flow_decay_score must be within [-1, 1]"
        );
        ensure!(
            !self.cvd_trend.trim().is_empty(),
            "cvd_trend must not be empty"
        );
        ensure!(
            (-1.0..=1.0).contains(&self.depth_pressure),
            "depth_pressure must be within [-1, 1]"
        );
        ensure!(
            self.data_quality.is_finite() && (0.0..=1.0).contains(&self.data_quality),
            "data_quality must be within [0, 1]"
        );
        ensure!(
            self.order_book_age_ms >= 0,
            "order_book_age_ms must be non-negative"
        );
        if let Some(depth_behavior) = &self.depth_behavior {
            depth_behavior.validate(self.end_ts_ms)?;
        }
        validate_optional_range("flow_imbalance", self.flow_imbalance, -1.0, 1.0)?;
        validate_optional_non_negative("aggressive_buy_qty", self.aggressive_buy_qty)?;
        validate_optional_non_negative("aggressive_sell_qty", self.aggressive_sell_qty)?;
        validate_optional_non_negative("trade_qty", self.trade_qty)?;
        validate_optional_non_negative("bid_depth_near", self.bid_depth_near)?;
        validate_optional_non_negative("ask_depth_near", self.ask_depth_near)?;
        validate_optional_non_negative("spread_bps", self.spread_bps)?;
        validate_optional_positive("open_interest", self.open_interest)?;
        validate_optional_finite("open_interest_change", self.open_interest_change)?;
        validate_optional_non_negative("liquidation_buy_qty", self.liquidation_buy_qty)?;
        validate_optional_non_negative("liquidation_sell_qty", self.liquidation_sell_qty)?;
        Ok(())
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct JointPathFeatureSpecV1 {
    pub names: Vec<String>,
    pub centers: Vec<f64>,
    pub scales: Vec<f64>,
    pub weights: Vec<f64>,
}

impl JointPathFeatureSpecV1 {
    pub fn validate(&self) -> anyhow::Result<()> {
        let feature_count = self.names.len();
        ensure!(feature_count > 0, "feature spec is empty");
        ensure!(
            self.centers.len() == feature_count
                && self.scales.len() == feature_count
                && self.weights.len() == feature_count,
            "feature spec vector lengths do not match"
        );
        ensure!(
            self.names.iter().all(|name| !name.trim().is_empty()),
            "feature name is empty"
        );
        for (index, value) in self.centers.iter().enumerate() {
            ensure!(value.is_finite(), "feature center {index} is not finite");
        }
        for (index, value) in self.scales.iter().enumerate() {
            ensure!(
                value.is_finite() && *value > 0.0,
                "feature scale {index} must be finite and positive"
            );
        }
        for (index, value) in self.weights.iter().enumerate() {
            ensure!(
                value.is_finite() && *value >= 0.0,
                "feature weight {index} must be finite and non-negative"
            );
        }
        ensure!(
            self.weights.iter().any(|weight| *weight > 0.0),
            "at least one feature weight must be positive"
        );
        Ok(())
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct JointPathStepV1 {
    pub source_frame_index: u64,
    pub source_end_ts_ms: i64,
    pub log_return_5s: f64,
    pub next_state_features: Vec<f64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct JointPathBlockV1 {
    pub block_id: String,
    pub sequence_id: String,
    pub anchor_features: Vec<f64>,
    pub steps: Vec<JointPathStepV1>,
}

fn validate_optional_finite(name: &str, value: Option<f64>) -> anyhow::Result<()> {
    if let Some(value) = value {
        ensure!(value.is_finite(), "{name} must be finite when present");
    }
    Ok(())
}

fn validate_optional_positive(name: &str, value: Option<f64>) -> anyhow::Result<()> {
    validate_optional_finite(name, value)?;
    if let Some(value) = value {
        ensure!(value > 0.0, "{name} must be positive when present");
    }
    Ok(())
}

fn validate_optional_non_negative(name: &str, value: Option<f64>) -> anyhow::Result<()> {
    validate_optional_finite(name, value)?;
    if let Some(value) = value {
        ensure!(value >= 0.0, "{name} must be non-negative when present");
    }
    Ok(())
}

fn validate_optional_range(
    name: &str,
    value: Option<f64>,
    lower: f64,
    upper: f64,
) -> anyhow::Result<()> {
    validate_optional_finite(name, value)?;
    if let Some(value) = value {
        ensure!(
            (lower..=upper).contains(&value),
            "{name} must be within [{lower}, {upper}] when present"
        );
    }
    Ok(())
}
