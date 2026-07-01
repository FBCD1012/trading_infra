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
    config: &Config,
    futures_1m: &RollingBuffer<Candle>,
    now: DateTime<Utc>,
) -> (LiveWindowState, bool) {
    if let Some(last_candle) = futures_1m.last().cloned() {
        let window_open = futures_1m
            .iter()
            .rev()
            .find(|c| ((c.open_time / 60_000) % config.event_window.length as i64) == 0)
            .map(|c| c.open)
            .unwrap_or(last_candle.open);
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
                minute_in_window: now.minute() % config.event_window.length,
                last_update: now,
                price_last_update: now,
                price_source: Default::default(),
                liquidity_last_update: None,
            },
            false,
        )
    } else {
        (
            LiveWindowState {
                window_open: 0.0,
                current_price: 0.0,
                window_ret: 0.0,
                window_cross_count: 0,
                minute_in_window: now.minute() % config.event_window.length,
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
                    self.settle_due_alpha_paper_samples()?;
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
        let minute_in_window = ts.minute() % self.config.event_window.length;
        if minute_in_window == 0 {
            self.live_window.window_open = candle.open;
            self.live_window.window_cross_count = 0;
        }
        let previous_price = self.live_window.current_price;
        self.live_window.current_price = candle.close;
        self.live_window.minute_in_window = minute_in_window;
        self.live_window.last_update = ts;
        self.live_window.price_last_update = ts;
        self.live_window.price_source = if candle.is_closed {
            CurrentPriceSource::ContinuousKlineClosedClose
        } else {
            CurrentPriceSource::ContinuousKlineLiveClose
        };
        self.live_window.window_ret = if self.live_window.window_open.abs() <= f64::EPSILON {
            0.0
        } else {
            candle.close / self.live_window.window_open - 1.0
        };
        if (previous_price < self.live_window.window_open
            && candle.close >= self.live_window.window_open)
            || (previous_price > self.live_window.window_open
                && candle.close <= self.live_window.window_open)
        {
            self.live_window.window_cross_count += 1;
        }
    }

    pub(super) fn current_warmup_status(&self) -> WarmupStatus {
        WarmupStatus::from_lengths(&self.config, self.futures_1m.len(), self.spot_1m.len())
    }
}
