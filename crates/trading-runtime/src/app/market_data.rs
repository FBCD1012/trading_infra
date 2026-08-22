use anyhow::Context;
use chrono::{DateTime, TimeZone, Timelike, Utc};

use super::{
    App,
    warmup::{WarmupStatus, push_closed_candle},
};
use crate::{
    buffer::rolling::RollingBuffer,
    config::Config,
    exchange::binance_ws::{MarketStreamMessage, candle_from_kline},
    liquidity::domain::types::CurrentPriceSource,
    types::{Candle, LiveWindowState},
};

pub(super) fn quiet_ticks_enabled() -> bool {
    std::env::var("QUIET_TICKS")
        .map(|value| matches!(value.as_str(), "1" | "true" | "TRUE" | "yes" | "YES"))
        .unwrap_or(false)
}

pub(super) fn due_scan_key(
    config: &Config,
    last_scan_key: Option<(i64, u32)>,
    now: DateTime<Utc>,
    scan_minute: u32,
) -> Option<(i64, u32)> {
    let realtime_bucket = now
        .timestamp_millis()
        .div_euclid(realtime_alpha_bucket_ms(config));
    let key = (realtime_bucket, scan_minute);
    (last_scan_key != Some(key)).then_some(key)
}

fn realtime_alpha_bucket_ms(config: &Config) -> i64 {
    config.alpha.evaluation_interval_ms.clamp(100, 5_000) as i64
}

pub(super) fn initialize_live_window(
    _config: &Config,
    futures_1m: &RollingBuffer<Candle>,
    now: DateTime<Utc>,
) -> (LiveWindowState, bool) {
    if let Some(last_candle) = futures_1m.last().cloned() {
        let window_start_ms = now
            .timestamp_millis()
            .div_euclid(crate::event_contract::SETTLEMENT_HORIZON_SECS as i64 * 1_000)
            * crate::event_contract::SETTLEMENT_HORIZON_SECS as i64
            * 1_000;
        let window_open = futures_1m
            .iter()
            .rev()
            .find(|candle| candle.open_time == window_start_ms)
            .map(|c| c.open)
            .unwrap_or(0.0);
        let anchor_ready = window_open.is_finite() && window_open > 0.0;
        (
            LiveWindowState {
                window_open,
                current_price: last_candle.close,
                window_ret: if window_open.abs() <= f64::EPSILON {
                    0.0
                } else {
                    last_candle.close / window_open - 1.0
                },
                window_cross_count: 0,
                minute_in_window: now.minute() % crate::event_contract::EVENT_WINDOW_MINUTES,
                last_update: now,
                price_last_update: now,
                price_source: Default::default(),
                liquidity_last_update: None,
            },
            !anchor_ready,
        )
    } else {
        (
            LiveWindowState {
                window_open: 0.0,
                current_price: 0.0,
                window_ret: 0.0,
                window_cross_count: 0,
                minute_in_window: now.minute() % crate::event_contract::EVENT_WINDOW_MINUTES,
                last_update: now,
                price_last_update: now,
                price_source: Default::default(),
                liquidity_last_update: None,
            },
            true,
        )
    }
}

impl App {
    pub(super) fn handle_market_stream(&mut self, msg: MarketStreamMessage) -> anyhow::Result<()> {
        match msg {
            MarketStreamMessage::Futures(event) => {
                let candle = candle_from_kline(&event.kline)?;
                let ts = Utc
                    .timestamp_millis_opt(event.event_time)
                    .single()
                    .context("invalid futures event time")?;
                self.health.futures_last_update = ts;
                if event.kline.interval == "1m" {
                    self.update_live_window(&candle, ts);
                }
                if candle.is_closed {
                    match event.kline.interval.as_str() {
                        "1m" => push_closed_candle(&mut self.futures_1m, candle),
                        "5m" => push_closed_candle(&mut self.futures_5m, candle),
                        "15m" => push_closed_candle(&mut self.futures_15m, candle),
                        _ => {}
                    }
                }
            }
            MarketStreamMessage::Spot(event) => {
                let candle = candle_from_kline(&event.kline)?;
                let ts = Utc
                    .timestamp_millis_opt(event.event_time)
                    .single()
                    .context("invalid spot event time")?;
                self.health.spot_last_update = ts;
                if candle.is_closed {
                    push_closed_candle(&mut self.spot_1m, candle);
                }
            }
            MarketStreamMessage::AggTrade(_) => {}
        }
        Ok(())
    }

    fn update_live_window(&mut self, candle: &Candle, ts: chrono::DateTime<Utc>) {
        update_live_window_from_candle(&mut self.live_window, candle, ts);
    }

    pub(super) fn current_warmup_status(&self) -> WarmupStatus {
        WarmupStatus::from_lengths(&self.config, self.futures_1m.len(), self.spot_1m.len())
    }
}

fn update_live_window_from_candle(
    live_window: &mut LiveWindowState,
    candle: &Candle,
    ts: chrono::DateTime<Utc>,
) {
    let event_window_ms = crate::event_contract::SETTLEMENT_HORIZON_SECS as i64 * 1_000;
    let current_window_start_ms =
        ts.timestamp_millis().div_euclid(event_window_ms) * event_window_ms;
    let previous_window_start_ms = live_window
        .last_update
        .timestamp_millis()
        .div_euclid(event_window_ms)
        * event_window_ms;
    let candle_contains_anchor = candle.open_time == current_window_start_ms;
    if current_window_start_ms != previous_window_start_ms {
        live_window.window_open = if candle_contains_anchor {
            candle.open
        } else {
            0.0
        };
        live_window.window_cross_count = 0;
    } else if live_window.window_open <= 0.0 && candle_contains_anchor {
        live_window.window_open = candle.open;
    }

    let previous_price = live_window.current_price;
    live_window.current_price = candle.close;
    live_window.minute_in_window = ts.minute() % crate::event_contract::EVENT_WINDOW_MINUTES;
    live_window.last_update = ts;
    live_window.price_last_update = ts;
    live_window.price_source = if candle.is_closed {
        CurrentPriceSource::ContinuousKlineClosedClose
    } else {
        CurrentPriceSource::ContinuousKlineLiveClose
    };
    live_window.window_ret = if live_window.window_open <= 0.0 {
        0.0
    } else {
        candle.close / live_window.window_open - 1.0
    };
    if live_window.window_open > 0.0
        && ((previous_price < live_window.window_open && candle.close >= live_window.window_open)
            || (previous_price > live_window.window_open
                && candle.close <= live_window.window_open))
    {
        live_window.window_cross_count += 1;
    }
}

#[cfg(test)]
mod tests {
    use chrono::{DateTime, Utc};

    use super::update_live_window_from_candle;
    use crate::types::{Candle, LiveWindowState};

    #[test]
    fn crossing_event_without_m0_candle_invalidates_old_anchor() {
        let previous = DateTime::from_timestamp_millis(599_000).expect("previous time");
        let mut live = LiveWindowState {
            window_open: 100.0,
            current_price: 100.0,
            window_ret: 0.0,
            window_cross_count: 2,
            minute_in_window: 9,
            last_update: previous,
            price_last_update: previous,
            price_source: Default::default(),
            liquidity_last_update: None,
        };
        let candle = Candle {
            open_time: 660_000,
            close_time: 720_000,
            open: 101.0,
            high: 102.0,
            low: 100.0,
            close: 101.5,
            volume: 1.0,
            is_closed: false,
        };
        let now = DateTime::<Utc>::from_timestamp_millis(660_100).expect("current time");

        update_live_window_from_candle(&mut live, &candle, now);

        assert_eq!(live.window_open, 0.0);
        assert_eq!(live.window_cross_count, 0);
    }
}
