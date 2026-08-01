use chrono::{DateTime, Utc};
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

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, PartialOrd, Ord)]
pub enum DataHealth {
    Ready,
    WarmingUp,
    Degraded,
    Stale,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, PartialOrd, Ord)]
pub enum MarketGrade {
    #[serde(rename = "A+")]
    APlus,
    A,
    #[serde(rename = "A-")]
    AMinus,
    B,
    C,
    D,
}

impl MarketGrade {
    pub fn label(self) -> &'static str {
        match self {
            MarketGrade::APlus => "A+",
            MarketGrade::A => "A",
            MarketGrade::AMinus => "A-",
            MarketGrade::B => "B",
            MarketGrade::C => "C",
            MarketGrade::D => "D",
        }
    }

    pub fn is_a_tier(self) -> bool {
        self <= MarketGrade::AMinus
    }

    pub fn shows_key_levels(self) -> bool {
        self <= MarketGrade::B
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub enum MarketState {
    TrendUp,
    TrendDown,
    Chop,
    LiquiditySweep,
    ExtremeVol,
    NoTrade,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Hash)]
pub enum MarketDirection {
    Long,
    Short,
    Range,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub enum MarketRegime {
    Unknown,
    TrendDown,
    TrendUp,
    Range,
    Breakdown,
    Breakout,
    Pullback,
    Exhaustion,
    HighVolNoise,
}

impl MarketRegime {
    pub fn label_cn(self) -> &'static str {
        match self {
            MarketRegime::Unknown => "未知",
            MarketRegime::TrendDown => "下跌趋势",
            MarketRegime::TrendUp => "上涨趋势",
            MarketRegime::Range => "震荡",
            MarketRegime::Breakdown => "向下破位",
            MarketRegime::Breakout => "向上突破",
            MarketRegime::Pullback => "破位回抽",
            MarketRegime::Exhaustion => "衰竭",
            MarketRegime::HighVolNoise => "高波动噪音",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct MarketRegimeSnapshot {
    pub regime: MarketRegime,
    pub direction: MarketDirection,
    pub confidence: u32,
    #[serde(default)]
    pub change_event: Option<String>,
    #[serde(default)]
    pub reasons: Vec<String>,
}

impl MarketRegimeSnapshot {
    pub fn label_cn(&self) -> &'static str {
        self.regime.label_cn()
    }
}

impl Default for MarketRegimeSnapshot {
    fn default() -> Self {
        Self {
            regime: MarketRegime::Range,
            direction: MarketDirection::Range,
            confidence: 50,
            change_event: None,
            reasons: vec!["CUSUM无事件".to_string()],
        }
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub enum KlineStructureBias {
    Long,
    Short,
    Range,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub enum KlineStructureSetup {
    None,
    LongSweepReclaim,
    ShortSweepRejection,
    LongContinuation,
    ShortContinuation,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub enum WavePattern {
    None,
    ThreePushPullbackLong,
    ThreePushPullbackShort,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub enum StaircasePhase {
    None,
    Building,
    Continuation,
    Exhaustion,
    Breakdown,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct StaircaseSnapshot {
    pub ready: bool,
    pub phase: StaircasePhase,
    pub phase_started: bool,
    pub push_count: usize,
    pub rising_low_count: usize,
    pub first_impulse_low: Option<f64>,
    pub latest_peak: Option<f64>,
    pub last_base_low: Option<f64>,
    pub last_base_high: Option<f64>,
    pub impulse_bps: f64,
    pub pullback_retrace: Option<f64>,
    pub base_bars: usize,
    pub peak_supertrend_distance_bps: Option<f64>,
    pub trigger_volume_ratio_20: f64,
    pub trigger_bar_return_bps: f64,
    pub breakdown_age_bars: Option<usize>,
    pub breakdown_confirmed: bool,
    pub quality_score: u32,
}

impl Default for StaircaseSnapshot {
    fn default() -> Self {
        Self {
            ready: false,
            phase: StaircasePhase::None,
            phase_started: false,
            push_count: 0,
            rising_low_count: 0,
            first_impulse_low: None,
            latest_peak: None,
            last_base_low: None,
            last_base_high: None,
            impulse_bps: 0.0,
            pullback_retrace: None,
            base_bars: 0,
            peak_supertrend_distance_bps: None,
            trigger_volume_ratio_20: 0.0,
            trigger_bar_return_bps: 0.0,
            breakdown_age_bars: None,
            breakdown_confirmed: false,
            quality_score: 0,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct WaveStructureSnapshot {
    pub ready: bool,
    pub pattern: WavePattern,
    pub direction: MarketDirection,
    pub impulse_bps: f64,
    pub pullback_bps: f64,
    pub pullback_retrace: Option<f64>,
    pub sentiment_score: i32,
}

impl Default for WaveStructureSnapshot {
    fn default() -> Self {
        Self {
            ready: false,
            pattern: WavePattern::None,
            direction: MarketDirection::Range,
            impulse_bps: 0.0,
            pullback_bps: 0.0,
            pullback_retrace: None,
            sentiment_score: 0,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct KlineStructureSnapshot {
    pub ready: bool,
    pub bias: KlineStructureBias,
    pub setup: KlineStructureSetup,
    pub range_high_35: Option<f64>,
    pub range_low_35: Option<f64>,
    pub mid_35: Option<f64>,
    pub position_in_range: Option<f64>,
    pub quality_score: u32,
    pub sweep_reclaim: bool,
}

impl Default for KlineStructureSnapshot {
    fn default() -> Self {
        Self {
            ready: false,
            bias: KlineStructureBias::Range,
            setup: KlineStructureSetup::None,
            range_high_35: None,
            range_low_35: None,
            mid_35: None,
            position_in_range: None,
            quality_score: 0,
            sweep_reclaim: false,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct SupertrendSnapshot {
    pub ready: bool,
    pub direction: MarketDirection,
    pub line: Option<f64>,
    pub flip_age: Option<usize>,
    pub distance_bps: Option<f64>,
}

impl Default for SupertrendSnapshot {
    fn default() -> Self {
        Self {
            ready: false,
            direction: MarketDirection::Range,
            line: None,
            flip_age: None,
            distance_bps: None,
        }
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub enum DynamicStructureState {
    Unknown,
    Neutral,
    LongAcceleration,
    ShortAcceleration,
    LongExhaustion,
    ShortExhaustion,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct DynamicStructureSnapshot {
    pub ready: bool,
    pub direction: MarketDirection,
    pub state: DynamicStructureState,
    pub price_push_3m_bps: f64,
    pub price_push_5m_bps: f64,
    pub supertrend_distance_bps: Option<f64>,
    pub supertrend_distance_delta_3m_bps: Option<f64>,
    pub lower_low_count_5: usize,
    pub higher_high_count_5: usize,
    pub stall_bars_3: usize,
}

impl Default for DynamicStructureSnapshot {
    fn default() -> Self {
        Self {
            ready: false,
            direction: MarketDirection::Range,
            state: DynamicStructureState::Unknown,
            price_push_3m_bps: 0.0,
            price_push_5m_bps: 0.0,
            supertrend_distance_bps: None,
            supertrend_distance_delta_3m_bps: None,
            lower_low_count_5: 0,
            higher_high_count_5: 0,
            stall_bars_3: 0,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct PullbackSnapshot {
    pub ready: bool,
    pub ema_stack_direction: MarketDirection,
    pub depth_bps: Option<f64>,
    pub touched_ema25: bool,
    pub touched_supertrend: bool,
    pub reclaimed_ema7: bool,
    pub confirmation_bars_after_touch: usize,
}

impl Default for PullbackSnapshot {
    fn default() -> Self {
        Self {
            ready: false,
            ema_stack_direction: MarketDirection::Range,
            depth_bps: None,
            touched_ema25: false,
            touched_supertrend: false,
            reclaimed_ema7: false,
            confirmation_bars_after_touch: 0,
        }
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub enum MarketAdvice {
    AllowTrade,
    SmallSize,
    NoTrade,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub enum AlertSeverity {
    Info,
    Warning,
    Danger,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub enum OiState {
    Healthy,
    CrowdedLong,
    CrowdedShort,
    ShortCovering,
    LongUnwind,
    Unknown,
}

pub use crate::liquidity::domain::types::*;
pub use crate::liquidity::service::contracts::*;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct RealtimeMicrostructureSnapshot {
    pub ready: bool,
    pub cvd_trend: Option<CvdTrend>,
    pub cvd_delta_60s: Option<f64>,
    pub depth_pressure: Option<DepthPressure>,
    pub flow_state: Option<MultiWindowFlowState>,
    pub vp_10m_position: Option<VolumeProfilePosition>,
    pub price_change_60s_bps: Option<f64>,
    pub data_confidence: Option<DataConfidence>,
    pub execution_grade: bool,
    pub max_latency_ms: Option<i64>,
    pub orderbook_age_ms: Option<i64>,
    pub liquidation_net_10m_usdt: Option<f64>,
    pub liquidation_long_10m_usdt: Option<f64>,
    pub liquidation_short_10m_usdt: Option<f64>,
    pub volume_profile_delta_10m: Option<f64>,
    pub price_cvd_divergence: Option<f64>,
    pub depth_support_per_min: Option<f64>,
    pub oi_change_bps_per_min: Option<f64>,
    pub generated_at_ms: Option<i64>,
}

impl Default for RealtimeMicrostructureSnapshot {
    fn default() -> Self {
        Self {
            ready: false,
            cvd_trend: None,
            cvd_delta_60s: None,
            depth_pressure: None,
            flow_state: None,
            vp_10m_position: None,
            price_change_60s_bps: None,
            data_confidence: None,
            execution_grade: false,
            max_latency_ms: None,
            orderbook_age_ms: None,
            liquidation_net_10m_usdt: None,
            liquidation_long_10m_usdt: None,
            liquidation_short_10m_usdt: None,
            volume_profile_delta_10m: None,
            price_cvd_divergence: None,
            depth_support_per_min: None,
            oi_change_bps_per_min: None,
            generated_at_ms: None,
        }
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
pub struct FeatureSnapshot {
    pub ts: i64,
    pub minute_in_window: u32,
    pub body_ratio_avg: f64,
    pub wick_noise: f64,
    pub fakeout_rate: f64,
    pub ema7: f64,
    pub ema25: f64,
    pub ema99: f64,
    pub ema7_slope: f64,
    pub ema25_slope: f64,
    pub ema20: f64,
    pub ema60: f64,
    pub ema20_slope: f64,
    pub ema60_slope: f64,
    pub ema20_5m: f64,
    pub ema60_5m: f64,
    pub ema20_slope_5m: f64,
    pub ema60_slope_5m: f64,
    pub atr: f64,
    pub atr_spike: f64,
    pub futures_ret_5m: f64,
    pub spot_ret_5m: f64,
    pub futures_spot_spread: f64,
    pub rsi6: f64,
    pub williams_r14: f64,
    pub oi_change_5m: f64,
    pub oi_accel: f64,
    pub window_ret: f64,
    pub window_cross_count: usize,
    pub futures_volume_ratio: f64,
    pub spot_volume_ratio: f64,
    pub kline_structure: KlineStructureSnapshot,
    pub wave_structure: WaveStructureSnapshot,
    #[serde(default)]
    pub staircase: StaircaseSnapshot,
    pub supertrend_1m: SupertrendSnapshot,
    pub supertrend_5m: SupertrendSnapshot,
    pub dynamic_structure: DynamicStructureSnapshot,
    pub pullback: PullbackSnapshot,
    #[serde(default)]
    pub market_regime: MarketRegimeSnapshot,
    #[serde(default)]
    pub microstructure: RealtimeMicrostructureSnapshot,
    #[serde(default)]
    pub ten_minute_pricing: TenMinuteBaseFeaturesV1,
}

impl Default for FeatureSnapshot {
    fn default() -> Self {
        Self {
            ts: 0,
            minute_in_window: 0,
            body_ratio_avg: 0.0,
            wick_noise: 0.0,
            fakeout_rate: 0.0,
            ema7: 0.0,
            ema25: 0.0,
            ema99: 0.0,
            ema7_slope: 0.0,
            ema25_slope: 0.0,
            ema20: 0.0,
            ema60: 0.0,
            ema20_slope: 0.0,
            ema60_slope: 0.0,
            ema20_5m: 0.0,
            ema60_5m: 0.0,
            ema20_slope_5m: 0.0,
            ema60_slope_5m: 0.0,
            atr: 0.0,
            atr_spike: 0.0,
            futures_ret_5m: 0.0,
            spot_ret_5m: 0.0,
            futures_spot_spread: 0.0,
            rsi6: 0.0,
            williams_r14: 0.0,
            oi_change_5m: 0.0,
            oi_accel: 0.0,
            window_ret: 0.0,
            window_cross_count: 0,
            futures_volume_ratio: 0.0,
            spot_volume_ratio: 0.0,
            kline_structure: KlineStructureSnapshot::default(),
            wave_structure: WaveStructureSnapshot::default(),
            staircase: StaircaseSnapshot::default(),
            supertrend_1m: SupertrendSnapshot::default(),
            supertrend_5m: SupertrendSnapshot::default(),
            dynamic_structure: DynamicStructureSnapshot::default(),
            pullback: PullbackSnapshot::default(),
            market_regime: MarketRegimeSnapshot::default(),
            microstructure: RealtimeMicrostructureSnapshot::default(),
            ten_minute_pricing: TenMinuteBaseFeaturesV1::default(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct MarketDecision {
    pub ts: i64,
    pub window_start: i64,
    pub scan_minute: u32,
    pub data_health: DataHealth,
    pub grade: MarketGrade,
    pub state: MarketState,
    pub direction: MarketDirection,
    pub advice: MarketAdvice,
    pub severity: AlertSeverity,
    pub score: u32,
    pub oi_state: OiState,
    pub reasons: Vec<String>,
    pub alpha_decision: Option<crate::alpha::AlphaDecision>,
    #[serde(default)]
    pub alpha_candidates: Vec<crate::alpha::AlphaCandidate>,
    #[serde(default)]
    pub alpha_window_event: Option<crate::alpha::AlphaWindowEvent>,
    #[serde(default)]
    pub alpha_triggered_now: Vec<crate::alpha::AlphaWindowTrigger>,
    pub market_structure_context: Option<crate::market_structure::MarketStructureContext>,
    pub liquidity_context: Option<LiquidityApiSnapshotV1>,
    pub features: FeatureSnapshot,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct LiquidityReadinessDiagnostics {
    pub checked_at: DateTime<Utc>,
    pub high_confidence_ready: bool,
    pub waited_ms: u64,
    pub poll_count: u32,
    pub scan_minute: Option<u32>,
    pub grade: Option<MarketGrade>,
    pub market_state: Option<MarketState>,
    pub direction: Option<MarketDirection>,
    pub advice: Option<MarketAdvice>,
    pub score: Option<u32>,
    pub decision_reasons: Vec<String>,
    pub snapshot_seen: bool,
    pub blockers: Vec<String>,
    pub data_health: DataHealth,
    pub data_confidence: Option<DataConfidence>,
    pub orderbook_status: Option<OrderBookStatus>,
    pub snapshot_execution_grade: Option<bool>,
    pub latency_execution_grade: Option<bool>,
    pub missing_feeds: Vec<String>,
    pub max_total_latency_ms: Option<i64>,
    pub max_orderbook_age_ms: Option<i64>,
    pub max_signal_latency_ms: i64,
    pub max_allowed_orderbook_age_ms: i64,
    pub depth_total_latency_ms: Option<i64>,
    pub agg_trade_total_latency_ms: Option<i64>,
    pub book_ticker_total_latency_ms: Option<i64>,
    pub snapshot_generated_at: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct LiveWindowState {
    pub window_open: f64,
    pub current_price: f64,
    pub window_ret: f64,
    pub window_cross_count: usize,
    pub minute_in_window: u32,
    pub last_update: DateTime<Utc>,
    #[serde(default = "Utc::now")]
    pub price_last_update: DateTime<Utc>,
    #[serde(default)]
    pub price_source: crate::liquidity::domain::types::CurrentPriceSource,
    #[serde(default)]
    pub liquidity_last_update: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Timestamped<T> {
    pub value: T,
    pub updated_at: DateTime<Utc>,
}
