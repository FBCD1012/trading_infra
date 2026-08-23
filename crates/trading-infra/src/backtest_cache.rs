use std::{
    fs,
    path::{Path, PathBuf},
};

use anyhow::Context;
use serde::{Serialize, de::DeserializeOwned};
use trading_core::{
    market_data::{Candle, OiPoint},
    recent_series::sort_dedup_keep_recent_by_key,
};

#[derive(Debug, Clone)]
pub struct BacktestCacheOptions {
    pub cache_dir: PathBuf,
    pub refresh: bool,
}

impl Default for BacktestCacheOptions {
    fn default() -> Self {
        Self {
            cache_dir: PathBuf::from(".cache/backtest"),
            refresh: false,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BacktestCacheKey {
    namespace: String,
    symbol: String,
    contract_type: Option<String>,
    interval: String,
}

impl BacktestCacheKey {
    pub fn new(
        namespace: impl Into<String>,
        symbol: impl Into<String>,
        contract_type: Option<impl Into<String>>,
        interval: impl Into<String>,
    ) -> Self {
        Self {
            namespace: namespace.into(),
            symbol: symbol.into(),
            contract_type: contract_type.map(Into::into),
            interval: interval.into(),
        }
    }
}

#[derive(Debug, Clone)]
pub struct BacktestSeriesCache {
    root: PathBuf,
}

impl BacktestSeriesCache {
    pub fn new(root: impl AsRef<Path>) -> Self {
        Self {
            root: root.as_ref().to_path_buf(),
        }
    }

    pub fn load_recent_candles(
        &self,
        key: &BacktestCacheKey,
        limit: usize,
    ) -> anyhow::Result<Option<Vec<Candle>>> {
        self.load_recent(key, limit, "candle", |candle: &Candle| candle.open_time)
    }

    pub fn store_recent_candles(
        &self,
        key: &BacktestCacheKey,
        candles: &[Candle],
        limit: usize,
    ) -> anyhow::Result<()> {
        self.store_recent(key, candles, limit, |candle| candle.open_time)
    }

    pub fn load_recent_oi_points(
        &self,
        key: &BacktestCacheKey,
        limit: usize,
    ) -> anyhow::Result<Option<Vec<OiPoint>>> {
        self.load_recent(key, limit, "oi", |point: &OiPoint| point.ts)
    }

    pub fn store_recent_oi_points(
        &self,
        key: &BacktestCacheKey,
        points: &[OiPoint],
        limit: usize,
    ) -> anyhow::Result<()> {
        self.store_recent(key, points, limit, |point| point.ts)
    }

    fn load_recent<T, K: Ord>(
        &self,
        key: &BacktestCacheKey,
        limit: usize,
        label: &str,
        key_of: impl FnMut(&T) -> K,
    ) -> anyhow::Result<Option<Vec<T>>>
    where
        T: DeserializeOwned,
    {
        let path = self.path_for(key);
        if !path.exists() {
            return Ok(None);
        }
        let bytes = fs::read(&path).with_context(|| format!("failed to read {:?}", path))?;
        let mut values: Vec<T> = serde_json::from_slice(&bytes)
            .with_context(|| format!("failed to parse {label} cache {:?}", path))?;
        sort_dedup_keep_recent_by_key(&mut values, limit, key_of);
        Ok(Some(values))
    }

    fn store_recent<T, K: Ord>(
        &self,
        key: &BacktestCacheKey,
        values: &[T],
        limit: usize,
        key_of: impl FnMut(&T) -> K,
    ) -> anyhow::Result<()>
    where
        T: Clone + Serialize,
    {
        fs::create_dir_all(&self.root)
            .with_context(|| format!("failed to create cache dir {:?}", self.root))?;
        let mut values = values.to_vec();
        sort_dedup_keep_recent_by_key(&mut values, limit, key_of);
        let path = self.path_for(key);
        let bytes = serde_json::to_vec(&values)?;
        fs::write(&path, bytes).with_context(|| format!("failed to write {:?}", path))
    }

    fn path_for(&self, key: &BacktestCacheKey) -> PathBuf {
        let contract = key.contract_type.as_deref().unwrap_or("none");
        let filename = format!(
            "{}_{}_{}_{}.json",
            sanitize_cache_part(&key.namespace),
            sanitize_cache_part(&key.symbol),
            sanitize_cache_part(contract),
            sanitize_cache_part(&key.interval)
        );
        self.root.join(filename)
    }
}

fn sanitize_cache_part(value: &str) -> String {
    value
        .chars()
        .map(|ch| {
            if ch.is_ascii_alphanumeric() || ch == '-' || ch == '_' {
                ch
            } else {
                '_'
            }
        })
        .collect()
}
