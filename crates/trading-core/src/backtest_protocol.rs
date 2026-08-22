use serde::Serialize;

use crate::{
    MarketDirection,
    market_facts::{
        KlineStructureBias, KlineStructureSetup, MarketGrade, PriceZone, SetupType, WavePattern,
    },
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum BacktestEntryMode {
    ScanClose,
    StructureEntry,
}

#[derive(Debug, Clone, Serialize)]
pub struct BacktestReport {
    pub total_signals: usize,
    pub source_candles: usize,
    pub entry_mode: BacktestEntryMode,
    pub horizons_minutes: Vec<usize>,
    pub notes: Vec<String>,
    pub signals: Vec<BacktestSignalResult>,
    pub summaries: Vec<BacktestGradeHorizonSummary>,
}

#[derive(Debug, Clone, Serialize)]
pub struct BacktestSignalResult {
    pub ts: i64,
    pub scan_minute: u32,
    pub grade: MarketGrade,
    pub direction: MarketDirection,
    pub score: u32,
    pub entry_price: f64,
    pub entry_open_time: i64,
    pub entry_mode: BacktestEntryMode,
    pub entry_triggered: bool,
    pub structure_setup_type: Option<SetupType>,
    pub structure_entry_zone: Option<PriceZone>,
    pub reasons: Vec<String>,
    pub kline_bias: KlineStructureBias,
    pub kline_setup: KlineStructureSetup,
    pub position_in_range: Option<f64>,
    pub fakeout_rate: f64,
    pub wick_noise: f64,
    pub session_bucket: String,
    pub atr_bps: Option<f64>,
    pub entry_distance_bps: Option<f64>,
    pub consecutive_direction_scans: usize,
    pub supertrend_1m_direction: MarketDirection,
    pub supertrend_5m_direction: MarketDirection,
    pub supertrend_1m_flip_age: Option<usize>,
    pub supertrend_5m_flip_age: Option<usize>,
    pub supertrend_1m_distance_bps: Option<f64>,
    pub supertrend_5m_distance_bps: Option<f64>,
    pub ema_stack_direction: MarketDirection,
    pub pullback_depth_bps: Option<f64>,
    pub pullback_touch_ema25: bool,
    pub pullback_touch_supertrend_1m: bool,
    pub pullback_reclaim_ema7: bool,
    pub pullback_confirmation_bars: usize,
    pub wave_pattern: WavePattern,
    pub wave_sentiment_score: i32,
    pub wave_impulse_bps: f64,
    pub wave_pullback_retrace: Option<f64>,
    pub outcomes: Vec<BacktestOutcome>,
}

#[derive(Debug, Clone, Serialize)]
pub struct BacktestOutcome {
    pub horizon_minutes: usize,
    pub directional_win: bool,
    pub terminal_return_bps: f64,
    pub max_favorable_bps: f64,
    pub max_adverse_bps: f64,
}

#[derive(Debug, Clone, Serialize)]
pub struct BacktestGradeHorizonSummary {
    pub grade: MarketGrade,
    pub horizon_minutes: usize,
    pub samples: usize,
    pub directional_win_rate: f64,
    pub avg_terminal_return_bps: f64,
    pub avg_favorable_bps: f64,
    pub avg_adverse_bps: f64,
}

impl BacktestReport {
    pub fn summary_for(
        &self,
        grade: MarketGrade,
        horizon_minutes: usize,
    ) -> Option<&BacktestGradeHorizonSummary> {
        self.summaries
            .iter()
            .find(|summary| summary.grade == grade && summary.horizon_minutes == horizon_minutes)
    }

    pub fn count_by_grade(&self, grade: MarketGrade) -> usize {
        self.signals
            .iter()
            .filter(|signal| signal.grade == grade)
            .count()
    }
}
