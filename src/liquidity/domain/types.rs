use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub enum OrderBookStatus {
    Ready,
    Stale,
    Unavailable,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub enum LiquidityStatus {
    Ready,
    CandleOnly,
    WarmingUp,
    Unavailable,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Hash)]
pub enum LiquiditySide {
    Above,
    Below,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub enum LiquiditySource {
    RangeHigh,
    RangeLow,
    WindowHigh,
    WindowLow,
    SwingHigh,
    SwingLow,
    EqualHigh,
    EqualLow,
    OrderBookAskWall,
    OrderBookBidWall,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub enum WallPersistenceState {
    Active,
    Absent,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub enum SweepRisk {
    Low,
    Medium,
    High,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub enum DataConfidence {
    High,
    Medium,
    Low,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub enum CvdTrend {
    Up,
    Down,
    Flat,
    Unavailable,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub enum PriceVolumeRelation {
    Consistent,
    Divergent,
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
pub enum WallQuality {
    Confirmed,
    SuspectSpoof,
    Absorbing,
    PossibleIceberg,
    Weak,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub enum SpoofRisk {
    Low,
    Medium,
    High,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub enum AbsorptionSignal {
    None,
    Weak,
    Strong,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub enum CurrentPriceSource {
    AggTradeLast,
    ContinuousKlineLiveClose,
    ContinuousKlineClosedClose,
    Unavailable,
}

impl Default for CurrentPriceSource {
    fn default() -> Self {
        Self::Unavailable
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub enum VolumeProfilePosition {
    BelowValueArea,
    InsideValueArea,
    AboveValueArea,
    Unknown,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct VolumeProfileNode {
    pub price: f64,
    pub volume: f64,
    pub buy_volume: f64,
    pub sell_volume: f64,
    pub delta_volume: f64,
    pub distance_bps: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct TickVolumeProfileSnapshot {
    pub ready: bool,
    pub window_secs: u64,
    pub coverage_secs: u64,
    pub bucket_size: f64,
    pub trade_count: usize,
    pub total_volume: f64,
    pub buy_volume: f64,
    pub sell_volume: f64,
    pub delta_volume: f64,
    pub poc_price: Option<f64>,
    pub value_area_high: Option<f64>,
    pub value_area_low: Option<f64>,
    pub nearest_upper_hvn: Option<VolumeProfileNode>,
    pub nearest_lower_hvn: Option<VolumeProfileNode>,
    pub nearest_upper_lvn: Option<VolumeProfileNode>,
    pub nearest_lower_lvn: Option<VolumeProfileNode>,
    pub buy_poc_price: Option<f64>,
    pub sell_poc_price: Option<f64>,
    pub delta_poc_price: Option<f64>,
    pub current_position: VolumeProfilePosition,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct LiquidityLevel {
    pub price: f64,
    pub side: LiquiditySide,
    pub source: Vec<LiquiditySource>,
    pub strength: u32,
    pub quantity: Option<f64>,
    pub notional_usdt: Option<f64>,
    pub distance_bps: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct OrderBookSummary {
    #[serde(default)]
    pub last_update_id: u64,
    pub best_bid: Option<f64>,
    pub best_ask: Option<f64>,
    pub spread: Option<f64>,
    pub spread_bps: Option<f64>,
    pub visible_bid_notional_usdt: f64,
    pub visible_ask_notional_usdt: f64,
    pub visible_bid_quantity: f64,
    pub visible_ask_quantity: f64,
    pub visible_bid_levels: usize,
    pub visible_ask_levels: usize,
    pub top_bids: Vec<OrderBookDepthLevel>,
    pub top_asks: Vec<OrderBookDepthLevel>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct OrderBookDepthLevel {
    pub price: f64,
    pub quantity: f64,
    pub notional_usdt: f64,
    pub distance_bps: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct LiquidityWallSnapshot {
    pub price: f64,
    pub qty: f64,
    pub notional_usdt: f64,
    pub distance_bps: f64,
    pub side: LiquiditySide,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct NeighborhoodBandProfile {
    pub band_bps: f64,
    pub visible_bid_qty: f64,
    pub visible_ask_qty: f64,
    pub visible_bid_notional_usdt: f64,
    pub visible_ask_notional_usdt: f64,
    pub largest_bid_wall: Option<LiquidityWallSnapshot>,
    pub largest_ask_wall: Option<LiquidityWallSnapshot>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct StructureLiquidityProfile {
    pub level_price: f64,
    pub level_side: LiquiditySide,
    pub level_sources: Vec<LiquiditySource>,
    pub level_strength: u32,
    pub level_distance_bps: f64,
    pub bands: Vec<NeighborhoodBandProfile>,
    pub wall_persistence_secs: u64,
    pub wall_persistence_state: WallPersistenceState,
    pub sweep_risk: SweepRisk,
    pub sweep_risk_reasons: Vec<String>,
    pub wall_disappear_count: u32,
    pub wall_reappear_count: u32,
    pub wall_current_notional_usdt: f64,
    pub wall_min_notional_usdt: f64,
    pub wall_max_notional_usdt: f64,
    pub wall_refill_ratio: f64,
    pub wall_recently_disappeared_after_short_life: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct TradeWindowFlow {
    pub aggressive_buy_qty: f64,
    pub aggressive_sell_qty: f64,
    pub net_qty: f64,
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
pub struct FlowWindowSummary {
    pub window_secs: u64,
    pub weight: f64,
    pub buy_qty: f64,
    pub sell_qty: f64,
    pub net_qty: f64,
    pub aggressor_imbalance: f64,
    pub price_change_bps: Option<f64>,
    pub impact_efficiency: Option<f64>,
    pub price_volume_relation: PriceVolumeRelation,
}

impl FlowWindowSummary {
    pub fn new(
        window_secs: u64,
        weight: f64,
        buy_qty: f64,
        sell_qty: f64,
        price_change_bps: Option<f64>,
    ) -> Self {
        let total_qty = buy_qty + sell_qty;
        let net_qty = buy_qty - sell_qty;
        let aggressor_imbalance = if total_qty > f64::EPSILON {
            net_qty.abs() / total_qty
        } else {
            0.0
        };
        let impact_efficiency = price_change_bps
            .filter(|price_change| price_change.is_finite() && total_qty > f64::EPSILON)
            .map(|price_change| price_change.abs() / total_qty);
        let price_volume_relation = match price_change_bps {
            Some(_) if net_qty.abs() <= f64::EPSILON => PriceVolumeRelation::Unavailable,
            Some(price_change) if price_change.abs() < 1.5 => PriceVolumeRelation::Divergent,
            Some(price_change) if price_change > 0.0 && net_qty > 0.0 => {
                PriceVolumeRelation::Consistent
            }
            Some(price_change) if price_change < 0.0 && net_qty < 0.0 => {
                PriceVolumeRelation::Consistent
            }
            Some(_) => PriceVolumeRelation::Divergent,
            None => PriceVolumeRelation::Unavailable,
        };

        Self {
            window_secs,
            weight,
            buy_qty,
            sell_qty,
            net_qty,
            aggressor_imbalance,
            price_change_bps,
            impact_efficiency,
            price_volume_relation,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct MultiWindowFlowProfile {
    pub windows: Vec<FlowWindowSummary>,
    pub flow_decay_score: f64,
    pub state: MultiWindowFlowState,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct TradeFlowSummary {
    pub price_change_10s_bps: Option<f64>,
    pub price_change_60s_bps: Option<f64>,
    #[serde(default)]
    pub realized_volatility_60s_bps: Option<f64>,
    #[serde(default)]
    pub realized_volatility_180s_bps: Option<f64>,
    #[serde(default)]
    pub realized_volatility_600s_bps: Option<f64>,
    #[serde(default)]
    pub realized_volatility: crate::liquidity::volatility::RealizedVolatilitySnapshot,
    pub window_10s: TradeWindowFlow,
    pub window_60s: TradeWindowFlow,
    pub cvd_delta_10s: f64,
    pub cvd_delta_60s: f64,
    pub cvd_trend: CvdTrend,
    pub price_volume_relation: PriceVolumeRelation,
    #[serde(default)]
    pub flow_windows: Vec<FlowWindowSummary>,
    #[serde(default)]
    pub flow_decay_score: f64,
    #[serde(default)]
    pub multi_window_flow_state: MultiWindowFlowState,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct LiquidationWindowFlow {
    pub long_liq_usdt: f64,
    pub short_liq_usdt: f64,
    pub net_long_minus_short_usdt: f64,
    pub event_count: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct LiquidationFlowSummary {
    pub window_1m: LiquidationWindowFlow,
    pub window_5m: LiquidationWindowFlow,
    #[serde(default)]
    pub window_10m: LiquidationWindowFlow,
    pub largest_liq_usdt_5m: f64,
    #[serde(default)]
    pub largest_liq_usdt_10m: f64,
    pub last_side: Option<String>,
    pub last_notional_usdt: Option<f64>,
    pub last_age_ms: Option<i64>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct DepthBandTrend {
    pub band_bps: f64,
    pub bid_notional_usdt: f64,
    pub ask_notional_usdt: f64,
    pub bid_change_pct_30s: Option<f64>,
    pub ask_change_pct_30s: Option<f64>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct WallEventSummary {
    pub price: f64,
    pub side: LiquiditySide,
    pub notional_usdt: f64,
    pub persistence_secs: u64,
    pub reliable: bool,
    pub quality: WallQuality,
    pub spoof_risk: SpoofRisk,
    pub absorption_signal: AbsorptionSignal,
    pub spoof_score: u32,
    pub absorption_score: u32,
    pub trade_confirmation_qty: f64,
    pub refill_ratio: f64,
    pub reasons: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct WallQualitySnapshot {
    pub price: f64,
    pub side: LiquiditySide,
    pub notional_usdt: f64,
    pub persistence_secs: u64,
    pub spoof_score: u32,
    pub absorption_score: u32,
    pub quality: WallQuality,
    pub spoof_risk: SpoofRisk,
    pub absorption_signal: AbsorptionSignal,
    pub reasons: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct MonitorSnapshot {
    pub data_confidence: DataConfidence,
    pub orderbook_age_ms: Option<i64>,
    pub trade_flow: Option<TradeFlowSummary>,
    pub tick_volume_profile: Option<TickVolumeProfileSnapshot>,
    pub volume_profiles: Vec<TickVolumeProfileSnapshot>,
    pub liquidation_flow: Option<LiquidationFlowSummary>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub estimated_liquidation_map: Option<crate::liquidation_map::EstimatedLiquidationMap>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retail_crowding: Option<crate::observation::retail_crowding::RetailCrowdingSnapshot>,
    pub depth_bands: Vec<DepthBandTrend>,
    pub depth_pressure: DepthPressure,
    pub wall_events: Vec<WallEventSummary>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct LiquidityMap {
    pub status: LiquidityStatus,
    pub orderbook_status: OrderBookStatus,
    pub current_price: f64,
    pub current_price_source: CurrentPriceSource,
    pub range_high: Option<f64>,
    pub range_low: Option<f64>,
    pub window_open: f64,
    pub window_high: Option<f64>,
    pub window_low: Option<f64>,
    pub orderbook_summary: Option<OrderBookSummary>,
    pub above: Vec<LiquidityLevel>,
    pub below: Vec<LiquidityLevel>,
    pub structure_profiles: Vec<StructureLiquidityProfile>,
    pub monitor: Option<MonitorSnapshot>,
}
