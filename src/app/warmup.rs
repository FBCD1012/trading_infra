use chrono::{DateTime, Utc};

use crate::{buffer::rolling::RollingBuffer, config::Config, types::Candle};

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct WarmupStatus {
    pub(super) futures_1m_have: usize,
    pub(super) futures_1m_required: usize,
    pub(super) spot_1m_have: usize,
    pub(super) spot_1m_required: usize,
}

impl WarmupStatus {
    pub(super) fn from_lengths(config: &Config, futures_1m_len: usize, spot_1m_len: usize) -> Self {
        Self {
            futures_1m_have: futures_1m_len,
            futures_1m_required: futures_1m_warmup_required(config),
            spot_1m_have: spot_1m_len,
            spot_1m_required: spot_1m_warmup_required(config),
        }
    }

    pub(super) fn is_complete(&self) -> bool {
        self.futures_1m_have >= self.futures_1m_required
            && self.spot_1m_have >= self.spot_1m_required
    }

    pub(super) fn remaining_minutes(&self) -> usize {
        self.futures_1m_required
            .saturating_sub(self.futures_1m_have)
            .max(self.spot_1m_required.saturating_sub(self.spot_1m_have))
    }

    pub(super) fn progress_label(&self) -> String {
        format!(
            "合约1m {}/{}, 现货1m {}/{}, 预计约{}分钟",
            self.futures_1m_have.min(self.futures_1m_required),
            self.futures_1m_required,
            self.spot_1m_have.min(self.spot_1m_required),
            self.spot_1m_required,
            self.remaining_minutes()
        )
    }
}

pub(super) fn futures_1m_warmup_required(config: &Config) -> usize {
    [
        config.kline_structure.window,
        99,
        config.ema.slow + config.ema.slope_window,
        config.atr.period + config.atr.spike_window,
        config.fakeout.range_window + config.fakeout.confirm_bars + 1,
        60,
    ]
    .into_iter()
    .max()
    .unwrap_or(config.kline_structure.window)
}

pub(super) fn spot_1m_warmup_required(_config: &Config) -> usize {
    60
}

pub(super) fn closed_recent_seed(
    mut candles: Vec<Candle>,
    limit: usize,
    now: DateTime<Utc>,
) -> Vec<Candle> {
    let now_ms = now.timestamp_millis();
    candles.retain(|candle| candle.is_closed && candle.close_time <= now_ms);
    candles.sort_by_key(|candle| candle.open_time);
    candles.dedup_by_key(|candle| candle.open_time);
    if candles.len() > limit {
        candles.split_off(candles.len() - limit)
    } else {
        candles
    }
}

pub(super) fn push_closed_candle(buffer: &mut RollingBuffer<Candle>, candle: Candle) {
    if candle.is_closed {
        buffer.push_or_replace_latest_by_key(candle, |candle| candle.open_time);
    }
}
