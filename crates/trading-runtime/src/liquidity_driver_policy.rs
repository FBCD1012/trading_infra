use std::time::Duration;

use chrono::{DateTime, Utc};
use tokio::sync::{broadcast, watch};
use trading_core::{
    liquidity_engine::{LiquidityEngineSnapshot, build_api_events},
    liquidity_service::LiquidityApiEventV1,
};
use trading_infra::{
    binance_depth::depth_stream_name,
    binance_ws::{
        BookTickerEvent, build_agg_trade_stream_name, build_book_ticker_stream_name,
        build_continuous_stream_name, build_liquidation_order_stream_name, combined_stream_url,
        single_stream_url,
    },
};

use crate::liquidity_monitor::AggTradeSample;

const FUTURES_MARKET_WS_BASE: &str = "wss://fstream.binance.com/market";
const FUTURES_PUBLIC_WS_BASE: &str = "wss://fstream.binance.com/public";
const REST_FALLBACK_MIN_INTERVAL: Duration = Duration::from_secs(1);
const REST_FALLBACK_RATE_LIMIT_COOLDOWN: Duration = Duration::from_secs(60);
const ORDERBOOK_RESYNC_FIRST_BACKOFF: Duration = Duration::from_secs(1);
const ORDERBOOK_RESYNC_SECOND_BACKOFF: Duration = Duration::from_secs(2);
const ORDERBOOK_RESYNC_MAX_BACKOFF: Duration = Duration::from_secs(5);
const FUTURES_SEED_RETRY_MAX_DELAY: Duration = Duration::from_secs(60);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LiquidityDriverPolicy {
    pub futures_pair: String,
    pub futures_contract_type: String,
    pub depth_speed: String,
    pub depth_ws_idle_timeout_ms: u64,
    pub book_ticker_ws_idle_timeout_ms: u64,
    pub agg_trade_ws_idle_timeout_ms: u64,
    pub agg_trade_rest_fallback_stale_ms: u64,
    pub liquidation_ws_idle_timeout_ms: u64,
    pub book_ticker_rest_fallback_timeout_ms: u64,
    pub agg_trade_rest_fallback_timeout_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LiquidityStreamUrls {
    pub futures: String,
    pub depth: String,
    pub trade: String,
    pub liquidation: String,
    pub book_ticker: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AggTradeRecoveryCursor {
    last_contiguous_id: Option<u64>,
    observed_high_watermark: Option<u64>,
}

impl AggTradeRecoveryCursor {
    pub fn observe_live_id(&mut self, id: u64) {
        let Some(last_contiguous_id) = self.last_contiguous_id else {
            self.last_contiguous_id = Some(id);
            self.observed_high_watermark = Some(id);
            return;
        };
        let gap_was_open = self
            .observed_high_watermark
            .is_some_and(|high| high > last_contiguous_id);
        self.observed_high_watermark =
            Some(self.observed_high_watermark.map_or(id, |high| high.max(id)));
        if !gap_was_open && id == last_contiguous_id.saturating_add(1) {
            self.last_contiguous_id = Some(id);
        }
    }

    pub fn observe_recovered_ids(&mut self, ids: impl IntoIterator<Item = u64>) {
        for id in ids {
            let Some(last_contiguous_id) = self.last_contiguous_id else {
                self.last_contiguous_id = Some(id);
                self.observed_high_watermark = Some(id);
                continue;
            };
            self.observed_high_watermark =
                Some(self.observed_high_watermark.map_or(id, |high| high.max(id)));
            if id == last_contiguous_id.saturating_add(1) {
                self.last_contiguous_id = Some(id);
            }
        }
    }

    pub fn next_expected_id(&self) -> Option<u64> {
        self.last_contiguous_id.map(|id| id.saturating_add(1))
    }

    pub fn has_gap(&self) -> bool {
        matches!(
            (self.last_contiguous_id, self.observed_high_watermark),
            (Some(contiguous), Some(high)) if high > contiguous
        )
    }
}

pub fn build_liquidity_stream_urls(policy: &LiquidityDriverPolicy) -> LiquidityStreamUrls {
    LiquidityStreamUrls {
        futures: combined_stream_url(
            FUTURES_MARKET_WS_BASE,
            &[build_continuous_stream_name(
                &policy.futures_pair,
                &policy.futures_contract_type,
                "1m",
            )],
        ),
        depth: combined_stream_url(
            FUTURES_PUBLIC_WS_BASE,
            &[depth_stream_name(&policy.futures_pair, &policy.depth_speed)],
        ),
        trade: combined_stream_url(
            FUTURES_MARKET_WS_BASE,
            &[build_agg_trade_stream_name(&policy.futures_pair)],
        ),
        liquidation: combined_stream_url(
            FUTURES_MARKET_WS_BASE,
            &[build_liquidation_order_stream_name(&policy.futures_pair)],
        ),
        book_ticker: single_stream_url(
            FUTURES_PUBLIC_WS_BASE,
            &build_book_ticker_stream_name(&policy.futures_pair),
        ),
    }
}

pub fn book_ticker_needs_rest_fallback(
    policy: &LiquidityDriverPolicy,
    latest: Option<&BookTickerEvent>,
    now: DateTime<Utc>,
) -> bool {
    latest
        .map(|value| {
            (now - value.local_received_at).num_milliseconds()
                > policy.book_ticker_ws_idle_timeout_ms as i64
        })
        .unwrap_or(true)
}

pub fn agg_trade_needs_rest_fallback(
    policy: &LiquidityDriverPolicy,
    latest: Option<&AggTradeSample>,
    now: DateTime<Utc>,
) -> bool {
    latest
        .map(|value| {
            (now - value.local_received_at).num_milliseconds()
                > policy.agg_trade_rest_fallback_stale_ms as i64
        })
        .unwrap_or(true)
}

pub fn agg_trade_recovery_needed(
    _policy: &LiquidityDriverPolicy,
    _latest: Option<&AggTradeSample>,
    _now: DateTime<Utc>,
    cursor: &AggTradeRecoveryCursor,
) -> bool {
    cursor.has_gap()
}

pub fn book_ticker_rest_fallback_timeout(policy: &LiquidityDriverPolicy) -> Duration {
    Duration::from_millis(policy.book_ticker_rest_fallback_timeout_ms)
}

pub fn agg_trade_rest_fallback_timeout(policy: &LiquidityDriverPolicy) -> Duration {
    Duration::from_millis(policy.agg_trade_rest_fallback_timeout_ms)
}

pub fn depth_websocket_idle_timeout(policy: &LiquidityDriverPolicy) -> Duration {
    Duration::from_millis(policy.depth_ws_idle_timeout_ms)
}

pub fn book_ticker_websocket_idle_timeout(policy: &LiquidityDriverPolicy) -> Duration {
    Duration::from_millis(policy.book_ticker_ws_idle_timeout_ms)
}

pub fn agg_trade_websocket_idle_timeout(policy: &LiquidityDriverPolicy) -> Duration {
    Duration::from_millis(policy.agg_trade_ws_idle_timeout_ms)
}

pub fn liquidation_websocket_idle_timeout(policy: &LiquidityDriverPolicy) -> Duration {
    Duration::from_millis(policy.liquidation_ws_idle_timeout_ms)
}

pub fn rest_fallback_retry_delay_for_failures(failures: u32) -> Duration {
    match failures {
        0 => REST_FALLBACK_MIN_INTERVAL,
        1 => Duration::from_secs(5),
        2 => Duration::from_secs(15),
        _ => REST_FALLBACK_RATE_LIMIT_COOLDOWN,
    }
}

pub fn rest_fallback_retry_delay_after_error(error: &str, failures: u32) -> Duration {
    if error.contains("HTTP status client error (429")
        || error.contains("Too Many Requests")
        || error.contains("HTTP status client error (418")
        || error.contains("I'm a teapot")
    {
        return REST_FALLBACK_RATE_LIMIT_COOLDOWN;
    }
    rest_fallback_retry_delay_for_failures(failures)
}

pub fn futures_seed_retry_delay(attempt: u32) -> Duration {
    let delay_secs = match attempt {
        0 => 1,
        1 => 5,
        2 => 15,
        3 => 30,
        _ => FUTURES_SEED_RETRY_MAX_DELAY.as_secs(),
    };
    Duration::from_secs(delay_secs).min(FUTURES_SEED_RETRY_MAX_DELAY)
}

pub fn book_ticker_initial_rest_retry_delay(policy: &LiquidityDriverPolicy) -> Duration {
    book_ticker_websocket_idle_timeout(policy)
}

pub fn depth_resync_delay_for_failure(failures: u32) -> Duration {
    match failures {
        0 => Duration::ZERO,
        1 => ORDERBOOK_RESYNC_FIRST_BACKOFF,
        2 => ORDERBOOK_RESYNC_SECOND_BACKOFF,
        _ => ORDERBOOK_RESYNC_MAX_BACKOFF,
    }
}

pub fn should_log_depth_resync_failure(failures: u32) -> bool {
    failures <= 3 || failures.is_multiple_of(5)
}

pub fn emit_engine_snapshot(
    snapshot_tx: &watch::Sender<LiquidityEngineSnapshot>,
    event_tx: &broadcast::Sender<LiquidityApiEventV1>,
    previous_snapshot: &mut LiquidityEngineSnapshot,
    next_snapshot: LiquidityEngineSnapshot,
) {
    let now = Utc::now();
    let source_event_id = format!(
        "liquidity:{}:{}",
        next_snapshot.generated_at.timestamp_millis(),
        next_snapshot
            .recent_agg_trades
            .last()
            .and_then(|trade| trade.aggregate_trade_id)
            .map(|value| value.to_string())
            .unwrap_or_else(|| "no-sequence".to_owned())
    );
    tracing::debug!(
        event_code = "feature.compute.completed",
        module = "liquidity-engine",
        symbol = %next_snapshot.symbol,
        phase = "snapshot",
        source = "binance-public-feeds",
        source_time_ms = next_snapshot.generated_at.timestamp_millis(),
        receive_time_ms = now.timestamp_millis(),
        age_ms = now.signed_duration_since(next_snapshot.generated_at).num_milliseconds(),
        execution_grade = next_snapshot.is_execution_grade,
        sequence_id = next_snapshot.recent_agg_trades.last().and_then(|trade| trade.aggregate_trade_id),
        event_id = %source_event_id,
        "liquidity snapshot computed"
    );
    let _ = snapshot_tx.send(next_snapshot.clone());
    for event in build_api_events(Some(previous_snapshot), &next_snapshot) {
        let _ = event_tx.send(event);
    }
    *previous_snapshot = next_snapshot;
}

#[cfg(test)]
mod recovery_cursor_tests {
    use super::AggTradeRecoveryCursor;

    #[test]
    fn newer_websocket_trade_cannot_advance_past_an_open_gap() {
        let mut cursor = AggTradeRecoveryCursor::default();
        cursor.observe_live_id(100);
        cursor.observe_live_id(105);
        cursor.observe_live_id(106);

        assert!(cursor.has_gap());
        assert_eq!(cursor.next_expected_id(), Some(101));
    }

    #[test]
    fn contiguous_rest_pages_close_the_original_gap() {
        let mut cursor = AggTradeRecoveryCursor::default();
        cursor.observe_live_id(100);
        cursor.observe_live_id(106);
        cursor.observe_recovered_ids([101, 102]);
        assert!(cursor.has_gap());

        cursor.observe_recovered_ids([103, 104, 105, 106]);
        assert!(!cursor.has_gap());
        assert_eq!(cursor.next_expected_id(), Some(107));
    }
}
