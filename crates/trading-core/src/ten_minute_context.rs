use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub enum CvdTrend {
    Up,
    Down,
    Flat,
    Unavailable,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub enum DepthPressure {
    BuyStrengthening,
    SellStrengthening,
    Mixed,
    Unavailable,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub enum VolumeProfilePosition {
    BelowValueArea,
    InsideValueArea,
    AboveValueArea,
    Unknown,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub enum MultiWindowFlowState {
    Unavailable,
    ImpulseOnly,
    EffectiveImpulse,
    AbsorbedFlow,
    AbsorptionConfirmed,
    ContinuationFlow,
    ValidContinuation,
    ExhaustedContinuation,
    LateChaseRisk,
    MeanReversionRisk,
}

impl Default for MultiWindowFlowState {
    fn default() -> Self {
        Self::Unavailable
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct TenMinuteBaseFeaturesV1 {
    pub schema_version: String,
    pub generated_at_ms: i64,
    pub ready: bool,
    pub blockers: Vec<String>,
    pub window_start_ms: i64,
    pub target_settlement_ms: i64,
    pub strike_price: Option<f64>,
    pub current_price: Option<f64>,
    pub distance_to_strike_bps: Option<f64>,
    pub remaining_secs: i64,
    pub window_progress: f64,
    pub strike_cross_count: usize,
    pub mfe_bps: Option<f64>,
    pub mae_bps: Option<f64>,
    pub return_60s_bps: Option<f64>,
    pub return_180s_bps: Option<f64>,
    pub return_300s_bps: Option<f64>,
    pub return_600s_bps: Option<f64>,
    pub realized_volatility_60s_bps: Option<f64>,
    pub realized_volatility_180s_bps: Option<f64>,
    pub realized_volatility_600s_bps: Option<f64>,
    pub upside_semivariance_bps2: Option<f64>,
    pub downside_semivariance_bps2: Option<f64>,
    pub jump_score: Option<f64>,
    pub remaining_volatility_bps: Option<f64>,
    pub z_to_strike: Option<f64>,
    pub spot_perp_lead_bps: Option<f64>,
    pub basis_change_bps: Option<f64>,
    pub oi_change_bps: Option<f64>,
    pub oi_acceleration_bps: Option<f64>,
}

impl Default for TenMinuteBaseFeaturesV1 {
    fn default() -> Self {
        Self {
            schema_version: "ten_minute_base.v1".to_string(),
            generated_at_ms: 0,
            ready: false,
            blockers: vec!["not_built".to_string()],
            window_start_ms: 0,
            target_settlement_ms: 0,
            strike_price: None,
            current_price: None,
            distance_to_strike_bps: None,
            remaining_secs: 0,
            window_progress: 0.0,
            strike_cross_count: 0,
            mfe_bps: None,
            mae_bps: None,
            return_60s_bps: None,
            return_180s_bps: None,
            return_300s_bps: None,
            return_600s_bps: None,
            realized_volatility_60s_bps: None,
            realized_volatility_180s_bps: None,
            realized_volatility_600s_bps: None,
            upside_semivariance_bps2: None,
            downside_semivariance_bps2: None,
            jump_score: None,
            remaining_volatility_bps: None,
            z_to_strike: None,
            spot_perp_lead_bps: None,
            basis_change_bps: None,
            oi_change_bps: None,
            oi_acceleration_bps: None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct TenMinuteOrderBookFeaturesV1 {
    pub schema_version: String,
    pub generated_at_ms: i64,
    pub ready: bool,
    pub blockers: Vec<String>,
    /// Features intentionally withheld from the model input because their
    /// former runtime meaning is no longer supported by the active protocol.
    pub withheld_features: Vec<String>,
    pub execution_grade: bool,
    pub max_latency_ms: Option<i64>,
    pub orderbook_age_ms: Option<i64>,
    pub spread_bps: Option<f64>,
    pub microprice_offset_bps: Option<f64>,
    pub depth_imbalance_l1: Option<f64>,
    pub depth_imbalance_l5: Option<f64>,
    pub depth_imbalance_l10: Option<f64>,
    pub mlofi_l1: Option<f64>,
    pub mlofi_l5: Option<f64>,
    pub mlofi_l10: Option<f64>,
    pub cancel_execute_imbalance: Option<f64>,
    pub vacuum_score: Option<f64>,
    pub flow_imbalance_10s: Option<f64>,
    pub flow_imbalance_30s: Option<f64>,
    pub flow_imbalance_60s: Option<f64>,
    pub flow_imbalance_180s: Option<f64>,
    pub flow_imbalance_300s: Option<f64>,
    pub flow_imbalance_600s: Option<f64>,
    pub impact_efficiency_10s: Option<f64>,
    pub impact_efficiency_60s: Option<f64>,
    pub impact_efficiency_600s: Option<f64>,
    pub flow_decay_score: Option<f64>,
    pub flow_state: Option<MultiWindowFlowState>,
    pub cvd_trend: Option<CvdTrend>,
    pub depth_pressure: Option<DepthPressure>,
    pub absorption_score: Option<f64>,
    pub refill_score: Option<f64>,
    pub liquidation_impulse_usdt: Option<f64>,
}

impl Default for TenMinuteOrderBookFeaturesV1 {
    fn default() -> Self {
        Self {
            schema_version: "ten_minute_orderbook.v1".to_string(),
            generated_at_ms: 0,
            ready: false,
            blockers: vec!["not_built".to_string()],
            withheld_features: Vec::new(),
            execution_grade: false,
            max_latency_ms: None,
            orderbook_age_ms: None,
            spread_bps: None,
            microprice_offset_bps: None,
            depth_imbalance_l1: None,
            depth_imbalance_l5: None,
            depth_imbalance_l10: None,
            mlofi_l1: None,
            mlofi_l5: None,
            mlofi_l10: None,
            cancel_execute_imbalance: None,
            vacuum_score: None,
            flow_imbalance_10s: None,
            flow_imbalance_30s: None,
            flow_imbalance_60s: None,
            flow_imbalance_180s: None,
            flow_imbalance_300s: None,
            flow_imbalance_600s: None,
            impact_efficiency_10s: None,
            impact_efficiency_60s: None,
            impact_efficiency_600s: None,
            flow_decay_score: None,
            flow_state: None,
            cvd_trend: None,
            depth_pressure: None,
            absorption_score: None,
            refill_score: None,
            liquidation_impulse_usdt: None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct TenMinuteCrossMarketFeaturesV1 {
    pub schema_version: String,
    pub generated_at_ms: i64,
    pub ready: bool,
    pub blockers: Vec<String>,
    pub source_market_key: String,
    pub source_contract_horizon_secs: Option<u64>,
    pub source_contract_start_time_ms: Option<i64>,
    pub source_contract_end_time_ms: Option<i64>,
    pub window_start_alignment_ms: Option<i64>,
    pub settlement_alignment_ms: Option<i64>,
    pub market_up_probability: Option<f64>,
    pub calibrated_up_probability: Option<f64>,
    pub probability_change_10s: Option<f64>,
    pub probability_change_30s: Option<f64>,
    pub spread: Option<f64>,
    pub quote_age_ms: Option<i64>,
    pub remaining_secs: Option<i64>,
    pub nearest_upper_target_probability: Option<f64>,
    pub nearest_lower_target_probability: Option<f64>,
}

impl Default for TenMinuteCrossMarketFeaturesV1 {
    fn default() -> Self {
        Self {
            schema_version: "ten_minute_cross_market.v1".to_string(),
            generated_at_ms: 0,
            ready: false,
            blockers: vec!["cross_market_not_built".to_string()],
            source_market_key: String::new(),
            source_contract_horizon_secs: None,
            source_contract_start_time_ms: None,
            source_contract_end_time_ms: None,
            window_start_alignment_ms: None,
            settlement_alignment_ms: None,
            market_up_probability: None,
            calibrated_up_probability: None,
            probability_change_10s: None,
            probability_change_30s: None,
            spread: None,
            quote_age_ms: None,
            remaining_secs: None,
            nearest_upper_target_probability: None,
            nearest_lower_target_probability: None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct TenMinutePricingContextV1 {
    pub schema_version: String,
    pub generated_at_ms: i64,
    pub base: TenMinuteBaseFeaturesV1,
    pub order_book: TenMinuteOrderBookFeaturesV1,
    pub cross_market: TenMinuteCrossMarketFeaturesV1,
}
