use std::time::{Duration, Instant};

use chrono::Utc;
use tokio::{sync::mpsc, time};
use tracing::debug;

use trading_core::{market_data::Candle, rolling_buffer::RollingBuffer};
use trading_infra::{
    binance_depth::subscribe_depth_stream,
    binance_ws::{
        AggTradeEvent, BookTickerEvent, FUTURES_MARKET_STREAM_IDLE_TIMEOUT, LiquidationOrderEvent,
        MarketStreamMessage, candle_from_kline, subscribe_agg_trade_stream,
        subscribe_book_ticker_stream, subscribe_liquidation_order_stream, subscribe_market_stream,
    },
    orderbook::DepthUpdate,
};

use crate::liquidity_monitor::{AggTradeSample, LiquidationSample};

pub async fn run_futures_stream(
    url: String,
    sender: mpsc::Sender<MarketStreamMessage>,
    proxy_url: Option<String>,
) {
    let mut backoff = ReconnectBackoff::new();
    loop {
        let connected_for = Instant::now();
        if let Err(err) = subscribe_market_stream(
            url.clone(),
            sender.clone(),
            true,
            FUTURES_MARKET_STREAM_IDLE_TIMEOUT,
            proxy_url.as_deref(),
        )
        .await
        {
            let delay = backoff.record_failure(connected_for.elapsed());
            if backoff.should_log_warning() {
                debug!(
                    "liquidity futures websocket reconnecting in {}s after error: {err:#}",
                    delay.as_secs()
                );
            }
            time::sleep(delay).await;
        }
    }
}

pub async fn run_depth_stream(
    url: String,
    sender: mpsc::Sender<DepthUpdate>,
    idle_timeout: Duration,
    proxy_url: Option<String>,
) {
    let mut backoff = ReconnectBackoff::new();
    loop {
        let connected_for = Instant::now();
        if let Err(err) = subscribe_depth_stream(
            url.clone(),
            sender.clone(),
            idle_timeout,
            proxy_url.as_deref(),
        )
        .await
        {
            let delay = backoff.record_failure(connected_for.elapsed());
            if backoff.should_log_warning() {
                debug!(
                    "liquidity depth websocket reconnecting in {}s after error: {err:#}",
                    delay.as_secs()
                );
            }
            time::sleep(delay).await;
        }
    }
}

pub async fn run_agg_trade_stream(
    url: String,
    sender: mpsc::Sender<AggTradeEvent>,
    idle_timeout: Duration,
    proxy_url: Option<String>,
) {
    let mut backoff = ReconnectBackoff::new();
    loop {
        let connected_for = Instant::now();
        if let Err(err) = subscribe_agg_trade_stream(
            url.clone(),
            sender.clone(),
            idle_timeout,
            proxy_url.as_deref(),
        )
        .await
        {
            let delay = backoff.record_failure(connected_for.elapsed());
            if backoff.should_log_warning() {
                debug!(
                    "liquidity agg trade websocket reconnecting in {}s after error: {err:#}",
                    delay.as_secs()
                );
            }
            time::sleep(delay).await;
        }
    }
}

pub async fn run_book_ticker_stream(
    url: String,
    sender: mpsc::Sender<BookTickerEvent>,
    idle_timeout: Duration,
    proxy_url: Option<String>,
) {
    let mut backoff = ReconnectBackoff::new();
    loop {
        let connected_for = Instant::now();
        if let Err(err) = subscribe_book_ticker_stream(
            url.clone(),
            sender.clone(),
            idle_timeout,
            proxy_url.as_deref(),
        )
        .await
        {
            let delay = backoff.record_failure(connected_for.elapsed());
            if backoff.should_log_warning() {
                debug!(
                    "liquidity book ticker websocket reconnecting in {}s after error: {err:#}",
                    delay.as_secs()
                );
            }
            time::sleep(delay).await;
        }
    }
}

pub async fn run_liquidation_order_stream(
    url: String,
    sender: mpsc::Sender<LiquidationOrderEvent>,
    idle_timeout: Duration,
    proxy_url: Option<String>,
) {
    let mut backoff = ReconnectBackoff::new();
    loop {
        let connected_for = Instant::now();
        if let Err(err) = subscribe_liquidation_order_stream(
            url.clone(),
            sender.clone(),
            idle_timeout,
            proxy_url.as_deref(),
        )
        .await
        {
            let delay = backoff.record_failure(connected_for.elapsed());
            if backoff.should_log_warning() {
                debug!(
                    "liquidity liquidation websocket reconnecting in {}s after error: {err:#}",
                    delay.as_secs()
                );
            }
            time::sleep(delay).await;
        }
    }
}

#[derive(Debug, Clone)]
struct ReconnectBackoff {
    failures: u32,
}

impl ReconnectBackoff {
    fn new() -> Self {
        Self { failures: 0 }
    }

    fn record_failure(&mut self, connected_for: Duration) -> Duration {
        if connected_for >= Duration::from_secs(30) {
            self.failures = 0;
        }
        self.failures = self.failures.saturating_add(1);
        reconnect_delay_for_attempt(self.failures)
    }

    fn should_log_warning(&self) -> bool {
        self.failures <= 3 || self.failures.is_multiple_of(5)
    }
}

pub(crate) fn reconnect_delay_for_attempt(attempt: u32) -> Duration {
    let capped = attempt.saturating_sub(1).min(5);
    Duration::from_secs(2_u64.saturating_pow(capped).clamp(1, 30))
}

pub fn push_closed_candle(buffer: &mut RollingBuffer<Candle>, candle: Candle) {
    if buffer
        .last()
        .is_some_and(|last| last.close_time == candle.close_time)
    {
        return;
    }
    buffer.push(candle);
}

pub fn merge_closed_candle_seed(buffer: &mut RollingBuffer<Candle>, seed: Vec<Candle>) {
    let mut candles = buffer.values();
    candles.extend(seed.into_iter().filter(|candle| candle.is_closed));
    candles.sort_by_key(|candle| candle.close_time);
    candles.dedup_by_key(|candle| candle.close_time);

    let keep_from = candles.len().saturating_sub(buffer.cap());
    let mut merged = RollingBuffer::new(buffer.cap());
    for candle in candles.into_iter().skip(keep_from) {
        merged.push(candle);
    }
    *buffer = merged;
}

pub fn apply_futures_message(
    buffer: &mut RollingBuffer<Candle>,
    live_candle: &mut Option<Candle>,
    message: MarketStreamMessage,
) -> anyhow::Result<bool> {
    if let MarketStreamMessage::Futures(event) = message {
        let candle = candle_from_kline(&event.kline)?;
        if candle.is_closed {
            push_closed_candle(buffer, candle.clone());
        }
        *live_candle = Some(candle);
        return Ok(true);
    }
    Ok(false)
}

pub fn agg_trade_sample_from_event(event: &AggTradeEvent) -> Option<AggTradeSample> {
    Some(AggTradeSample {
        aggregate_trade_id: event.aggregate_trade_id,
        ts: chrono::DateTime::<Utc>::from_timestamp_millis(event.trade_time)?,
        price: event.price.parse().ok()?,
        quantity: event.quantity.parse().ok()?,
        aggressive_buy: !event.is_buyer_maker,
        exchange_event_time: chrono::DateTime::<Utc>::from_timestamp_millis(event.event_time),
        transaction_time: chrono::DateTime::<Utc>::from_timestamp_millis(event.trade_time),
        local_received_at: event.local_received_at,
    })
}

pub fn liquidation_sample_from_event(event: &LiquidationOrderEvent) -> Option<LiquidationSample> {
    let quantity = event.quantity_f64()?;
    let avg_price = event.avg_price_f64()?;
    Some(LiquidationSample {
        ts: chrono::DateTime::<Utc>::from_timestamp_millis(event.order.trade_time)?,
        symbol: event.symbol().to_string(),
        side: event.side().to_string(),
        quantity,
        avg_price,
        notional_usdt: quantity * avg_price,
        is_long_liquidation: event.is_long_liquidation(),
        exchange_event_time: chrono::DateTime::<Utc>::from_timestamp_millis(event.event_time),
        transaction_time: chrono::DateTime::<Utc>::from_timestamp_millis(event.order.trade_time),
        local_received_at: event.local_received_at,
    })
}

#[cfg(test)]
mod tests {
    use super::{
        ReconnectBackoff, liquidation_sample_from_event, merge_closed_candle_seed,
        reconnect_delay_for_attempt,
    };
    use chrono::Utc;
    use std::time::Duration;
    use trading_core::{market_data::Candle, rolling_buffer::RollingBuffer};
    use trading_infra::binance_ws::{LiquidationOrderEvent, LiquidationOrderPayload};

    #[test]
    fn deferred_candle_seed_merges_without_reordering_live_candles() {
        let mut buffer = RollingBuffer::new(3);
        buffer.push(Candle {
            open_time: 3,
            close_time: 3,
            open: 103.0,
            high: 103.0,
            low: 103.0,
            close: 103.0,
            volume: 1.0,
            is_closed: true,
        });
        merge_closed_candle_seed(
            &mut buffer,
            vec![
                Candle {
                    open_time: 1,
                    close_time: 1,
                    open: 101.0,
                    high: 101.0,
                    low: 101.0,
                    close: 101.0,
                    volume: 1.0,
                    is_closed: true,
                },
                Candle {
                    open_time: 2,
                    close_time: 2,
                    open: 102.0,
                    high: 102.0,
                    low: 102.0,
                    close: 102.0,
                    volume: 1.0,
                    is_closed: true,
                },
            ],
        );

        assert_eq!(
            buffer
                .values()
                .iter()
                .map(|candle| candle.close_time)
                .collect::<Vec<_>>(),
            vec![1, 2, 3]
        );
    }

    #[test]
    fn websocket_reconnect_delay_uses_capped_exponential_backoff() {
        assert_eq!(reconnect_delay_for_attempt(1), Duration::from_secs(1));
        assert_eq!(reconnect_delay_for_attempt(2), Duration::from_secs(2));
        assert_eq!(reconnect_delay_for_attempt(3), Duration::from_secs(4));
        assert_eq!(reconnect_delay_for_attempt(6), Duration::from_secs(30));
        assert_eq!(reconnect_delay_for_attempt(20), Duration::from_secs(30));
    }

    #[test]
    fn websocket_backoff_resets_after_stable_connection() {
        let mut backoff = ReconnectBackoff::new();
        assert_eq!(
            backoff.record_failure(Duration::from_secs(0)),
            Duration::from_secs(1)
        );
        assert_eq!(
            backoff.record_failure(Duration::from_secs(0)),
            Duration::from_secs(2)
        );
        assert_eq!(
            backoff.record_failure(Duration::from_secs(31)),
            Duration::from_secs(1)
        );
    }

    #[test]
    fn liquidation_sample_from_force_order_event_marks_long_and_short_liquidations() {
        let now = Utc::now();
        let sell_event = LiquidationOrderEvent {
            event_type: "forceOrder".to_string(),
            event_time: 1_710_000_000_000,
            order: LiquidationOrderPayload {
                symbol: "BTCUSDT".to_string(),
                side: "SELL".to_string(),
                quantity: "0.50".to_string(),
                price: "64000.0".to_string(),
                avg_price: "63950.0".to_string(),
                trade_time: 1_710_000_000_100,
            },
            local_received_at: now,
        };
        let buy_event = LiquidationOrderEvent {
            order: LiquidationOrderPayload {
                side: "BUY".to_string(),
                ..sell_event.order.clone()
            },
            ..sell_event.clone()
        };

        let sell = liquidation_sample_from_event(&sell_event).expect("SELL should parse");
        let buy = liquidation_sample_from_event(&buy_event).expect("BUY should parse");

        assert!(sell.is_long_liquidation);
        assert!(!buy.is_long_liquidation);
        assert_eq!(sell.notional_usdt, 31_975.0);
        assert_eq!(buy.notional_usdt, 31_975.0);
    }
}
