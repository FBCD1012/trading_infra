//! Market-data acquisition for recent Binance backtests.
//!
//! This module owns the I/O boundary used by the runtime backtest producer:
//! request sizing, the optional on-disk cache, and the open-interest fallback
//! policy.  Formula execution remains in `trading-runtime`.

use anyhow::Context;
use trading_core::market_data::{Candle, OiPoint};

use crate::{
    backtest_cache::{BacktestCacheKey, BacktestCacheOptions, BacktestSeriesCache},
    binance_rest::BinanceRestClient,
};

const MAX_RECENT_BACKTEST_1M_LIMIT: usize = 2_000_000;
const MAX_RECENT_BACKTEST_5M_LIMIT: usize = 500_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BacktestFetchPlan {
    pub futures_1m_limit: usize,
    pub futures_5m_limit: usize,
    pub spot_1m_limit: usize,
    pub oi_5m_limit: usize,
}

#[derive(Debug, Clone)]
pub struct BacktestDataRequest {
    pub futures_pair: String,
    pub futures_contract_type: String,
    pub spot_symbol: String,
    pub fetch_plan: BacktestFetchPlan,
    pub cache_options: Option<BacktestCacheOptions>,
}

#[derive(Debug, Default)]
pub struct BacktestMarketData {
    pub futures_1m: Vec<Candle>,
    pub futures_5m: Vec<Candle>,
    pub spot_1m: Vec<Candle>,
    pub oi_points: Vec<OiPoint>,
    pub notes: Vec<String>,
}

pub fn planned_backtest_fetches(
    limit: usize,
    horizons_minutes: &[usize],
    kline_5m_lookback: usize,
) -> BacktestFetchPlan {
    let max_horizon = horizons_minutes.iter().copied().max().unwrap_or(10);
    let requested_1m = limit
        .max(120 + max_horizon)
        .min(MAX_RECENT_BACKTEST_1M_LIMIT);
    let requested_5m = ((requested_1m / 5) + kline_5m_lookback + 10)
        .max(80)
        .min(MAX_RECENT_BACKTEST_5M_LIMIT);
    BacktestFetchPlan {
        futures_1m_limit: requested_1m,
        futures_5m_limit: requested_5m,
        spot_1m_limit: requested_1m,
        oi_5m_limit: requested_5m.min(500),
    }
}

pub async fn fetch_backtest_market_data(
    request: BacktestDataRequest,
) -> anyhow::Result<BacktestMarketData> {
    let client = BinanceRestClient::new();
    let cache = request
        .cache_options
        .as_ref()
        .map(|options| BacktestSeriesCache::new(&options.cache_dir));
    let refresh_cache = request
        .cache_options
        .as_ref()
        .is_some_and(|options| options.refresh);
    let plan = request.fetch_plan;

    let futures_1m = fetch_cached_continuous_klines(
        &client,
        cache.as_ref(),
        refresh_cache,
        &request.futures_pair,
        &request.futures_contract_type,
        "1m",
        plan.futures_1m_limit,
    )
    .await
    .context("failed to fetch futures 1m klines for backtest")?;
    let futures_5m = fetch_cached_continuous_klines(
        &client,
        cache.as_ref(),
        refresh_cache,
        &request.futures_pair,
        &request.futures_contract_type,
        "5m",
        plan.futures_5m_limit,
    )
    .await
    .context("failed to fetch futures 5m klines for backtest")?;
    let spot_1m = fetch_cached_spot_klines(
        &client,
        cache.as_ref(),
        refresh_cache,
        &request.spot_symbol,
        "1m",
        plan.spot_1m_limit,
    )
    .await
    .context("failed to fetch spot 1m klines for backtest")?;

    let oi_key = BacktestCacheKey::new(
        "oi",
        &request.futures_pair,
        Some(&request.futures_contract_type),
        "5m",
    );
    let cached_oi_points = cache
        .as_ref()
        .and_then(|cache| {
            cache
                .load_recent_oi_points(&oi_key, plan.oi_5m_limit)
                .transpose()
        })
        .transpose()?;
    let (oi_points, oi_note) = if should_fetch_backtest_oi_history(
        cached_oi_points.as_deref(),
        refresh_cache,
        plan.oi_5m_limit,
    ) {
        resolve_backtest_oi_history(
            client
                .fetch_open_interest_hist(&request.futures_pair, "5m", plan.oi_5m_limit)
                .await,
            cached_oi_points,
        )
    } else {
        (cached_oi_points.unwrap_or_default(), None)
    };
    if !oi_points.is_empty() {
        if let Some(cache) = cache.as_ref() {
            cache.store_recent_oi_points(&oi_key, &oi_points, plan.oi_5m_limit)?;
        }
    }

    let mut notes = Vec::new();
    if let Some(note) = oi_note {
        notes.push(note);
    }
    Ok(BacktestMarketData {
        futures_1m,
        futures_5m,
        spot_1m,
        oi_points,
        notes,
    })
}

async fn fetch_cached_continuous_klines(
    client: &BinanceRestClient,
    cache: Option<&BacktestSeriesCache>,
    refresh_cache: bool,
    pair: &str,
    contract_type: &str,
    interval: &str,
    limit: usize,
) -> anyhow::Result<Vec<Candle>> {
    let key = BacktestCacheKey::new("futures", pair, Some(contract_type), interval);
    if let Some(cache) = cache
        && !refresh_cache
        && let Some(cached) = cache.load_recent_candles(&key, limit)?
        && cached.len() >= limit
    {
        return Ok(cached);
    }
    let candles = client
        .fetch_recent_continuous_klines(pair, contract_type, interval, limit)
        .await?;
    if let Some(cache) = cache {
        cache.store_recent_candles(&key, &candles, limit)?;
    }
    Ok(candles)
}

async fn fetch_cached_spot_klines(
    client: &BinanceRestClient,
    cache: Option<&BacktestSeriesCache>,
    refresh_cache: bool,
    symbol: &str,
    interval: &str,
    limit: usize,
) -> anyhow::Result<Vec<Candle>> {
    let key = BacktestCacheKey::new("spot", symbol, Option::<String>::None, interval);
    if let Some(cache) = cache
        && !refresh_cache
        && let Some(cached) = cache.load_recent_candles(&key, limit)?
        && cached.len() >= limit
    {
        return Ok(cached);
    }
    let candles = client
        .fetch_recent_spot_klines(symbol, interval, limit)
        .await?;
    if let Some(cache) = cache {
        cache.store_recent_candles(&key, &candles, limit)?;
    }
    Ok(candles)
}

pub fn resolve_backtest_oi_history(
    fetch_result: anyhow::Result<Vec<OiPoint>>,
    cached_points: Option<Vec<OiPoint>>,
) -> (Vec<OiPoint>, Option<String>) {
    match fetch_result {
        Ok(points) => (points, None),
        Err(err) => {
            if let Some(cached) = cached_points.filter(|points| !points.is_empty()) {
                (
                    cached,
                    Some(format!("OI历史拉取失败，回退到缓存OI序列：{}", err)),
                )
            } else {
                (
                    Vec::new(),
                    Some(format!("OI历史拉取失败，本次回测按空OI序列运行：{}", err)),
                )
            }
        }
    }
}

pub fn should_fetch_backtest_oi_history(
    cached_points: Option<&[OiPoint]>,
    refresh_cache: bool,
    required_points: usize,
) -> bool {
    refresh_cache || cached_points.is_none_or(|points| points.len() < required_points)
}
