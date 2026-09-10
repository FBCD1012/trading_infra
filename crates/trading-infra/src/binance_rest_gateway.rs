use std::{
    collections::BTreeMap,
    sync::{Arc, OnceLock, Weak},
    time::Duration,
};

use anyhow::Context;
use chrono::Utc;
use reqwest::{Client, StatusCode, header::RETRY_AFTER};
use serde::{Deserialize, Serialize};
use tokio::sync::Mutex;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RestRequestClass {
    AggTradeRecovery,
    DepthResync,
    CurrentPrice,
    OpenInterest,
    Kline,
    HistoricalResearch,
}

impl RestRequestClass {
    pub const fn priority(self) -> u8 {
        match self {
            Self::AggTradeRecovery => 0,
            Self::DepthResync => 1,
            Self::CurrentPrice => 2,
            Self::OpenInterest => 3,
            Self::Kline => 4,
            Self::HistoricalResearch => 5,
        }
    }

    pub const fn weight(self) -> u32 {
        match self {
            Self::AggTradeRecovery => 20,
            Self::DepthResync => 20,
            Self::CurrentPrice | Self::OpenInterest => 1,
            Self::Kline => 2,
            Self::HistoricalResearch => 5,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct RestRequestKey {
    path: String,
    query: BTreeMap<String, String>,
}

impl RestRequestKey {
    pub fn new<K, V, I>(path: impl Into<String>, query: I) -> Self
    where
        K: Into<String>,
        V: Into<String>,
        I: IntoIterator<Item = (K, V)>,
    {
        Self {
            path: path.into(),
            query: query
                .into_iter()
                .map(|(key, value)| (key.into(), value.into()))
                .collect(),
        }
    }

    pub fn path(&self) -> &str {
        &self.path
    }

    pub fn query(&self) -> &BTreeMap<String, String> {
        &self.query
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QueuedRequest {
    pub key: RestRequestKey,
    pub class: RestRequestClass,
    sequence: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EnqueueResult {
    Queued,
    Coalesced,
}

#[derive(Debug, Default)]
pub struct GatewayQueue {
    next_sequence: u64,
    pending: BTreeMap<RestRequestKey, QueuedRequest>,
}

impl GatewayQueue {
    pub fn enqueue(&mut self, key: RestRequestKey, class: RestRequestClass) -> EnqueueResult {
        if self.pending.contains_key(&key) {
            return EnqueueResult::Coalesced;
        }
        let request = QueuedRequest {
            key: key.clone(),
            class,
            sequence: self.next_sequence,
        };
        self.next_sequence = self.next_sequence.saturating_add(1);
        self.pending.insert(key, request);
        EnqueueResult::Queued
    }

    pub fn pop_next(&mut self) -> Option<QueuedRequest> {
        let key = self
            .pending
            .values()
            .min_by_key(|request| (request.class.priority(), request.sequence))?
            .key
            .clone();
        self.pending.remove(&key)
    }

    pub fn len(&self) -> usize {
        self.pending.len()
    }

    pub fn is_empty(&self) -> bool {
        self.pending.is_empty()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CooldownReason {
    Http429,
    Http418,
}

#[derive(Debug, Clone, Default)]
pub struct RateLimitState {
    cooldown_until_ms: Option<i64>,
    cooldown_reason: Option<CooldownReason>,
}

impl RateLimitState {
    pub fn observe_cooldown(&mut self, now_ms: i64, duration_ms: i64, reason: CooldownReason) {
        let proposed = now_ms.saturating_add(duration_ms.max(0));
        if self
            .cooldown_until_ms
            .is_none_or(|current| proposed > current)
        {
            self.cooldown_until_ms = Some(proposed);
            self.cooldown_reason = Some(reason);
        }
    }

    pub fn is_blocked(&self, now_ms: i64) -> bool {
        self.cooldown_until_ms
            .is_some_and(|deadline| now_ms < deadline)
    }

    pub fn cooldown_until_ms(&self) -> Option<i64> {
        self.cooldown_until_ms
    }

    pub fn cooldown_reason(&self) -> Option<CooldownReason> {
        self.cooldown_reason
    }
}

#[derive(Debug, Clone)]
struct CachedResponse {
    expires_at_ms: i64,
    body: Vec<u8>,
}

#[derive(Debug, Default)]
pub struct SharedBinanceRestGateway {
    rate_limit: Mutex<RateLimitState>,
    cache: Mutex<BTreeMap<RestRequestKey, CachedResponse>>,
    key_locks: Mutex<BTreeMap<RestRequestKey, Weak<Mutex<()>>>>,
}

#[derive(Debug, Clone, Serialize)]
pub struct SharedGatewayStatus {
    pub cooldown_until_ms: Option<i64>,
    pub cooldown_reason: Option<String>,
    pub cached_responses: usize,
    pub active_request_keys: usize,
}

impl SharedBinanceRestGateway {
    pub async fn status(&self) -> SharedGatewayStatus {
        let rate_limit = self.rate_limit.lock().await;
        let cooldown_reason = rate_limit.cooldown_reason().map(|reason| match reason {
            CooldownReason::Http429 => "http_429".to_string(),
            CooldownReason::Http418 => "http_418".to_string(),
        });
        SharedGatewayStatus {
            cooldown_until_ms: rate_limit.cooldown_until_ms(),
            cooldown_reason,
            cached_responses: self.cache.lock().await.len(),
            active_request_keys: self
                .key_locks
                .lock()
                .await
                .values()
                .filter(|lock| lock.strong_count() > 0)
                .count(),
        }
    }
    pub async fn get(
        &self,
        client: &Client,
        url: &str,
        query: &[(String, String)],
        class: RestRequestClass,
        cache_ttl: Duration,
        request_timeout: Option<Duration>,
        label: &str,
    ) -> anyhow::Result<Vec<u8>> {
        let key = RestRequestKey::new(url, query.iter().cloned());
        let key_lock = {
            let mut locks = self.key_locks.lock().await;
            if let Some(lock) = locks.get(&key).and_then(Weak::upgrade) {
                lock
            } else {
                let lock = Arc::new(Mutex::new(()));
                locks.insert(key.clone(), Arc::downgrade(&lock));
                lock
            }
        };
        let _request_guard = key_lock.lock().await;
        let now_ms = Utc::now().timestamp_millis();

        if let Some(body) = self.cached(&key, now_ms).await {
            return Ok(body);
        }
        {
            let rate_limit = self.rate_limit.lock().await;
            if rate_limit.is_blocked(now_ms) {
                anyhow::bail!(
                    "Binance REST global cooldown active until {} after {:?}",
                    rate_limit.cooldown_until_ms().unwrap_or(now_ms),
                    rate_limit.cooldown_reason()
                );
            }
        }

        let mut request = client.get(url).query(query);
        if let Some(timeout) = request_timeout {
            request = request.timeout(timeout);
        }
        let response = request
            .send()
            .await
            .with_context(|| format!("failed to request {label}"))?;
        let status = response.status();
        if status == StatusCode::TOO_MANY_REQUESTS || status.as_u16() == 418 {
            let retry_after = response
                .headers()
                .get(RETRY_AFTER)
                .and_then(|value| value.to_str().ok())
                .and_then(|value| value.parse::<i64>().ok())
                .map(|seconds| seconds.saturating_mul(1_000));
            let (reason, fallback_ms) = if status.as_u16() == 418 {
                (CooldownReason::Http418, 120_000)
            } else {
                (CooldownReason::Http429, 5_000)
            };
            self.rate_limit.lock().await.observe_cooldown(
                now_ms,
                retry_after.unwrap_or(fallback_ms).max(fallback_ms),
                reason,
            );
        }
        let body = response
            .error_for_status()
            .with_context(|| format!("{label} request failed"))?
            .bytes()
            .await
            .with_context(|| format!("failed to read {label}"))?
            .to_vec();
        if !cache_ttl.is_zero() {
            let ttl_ms = i64::try_from(cache_ttl.as_millis()).unwrap_or(i64::MAX);
            self.cache.lock().await.insert(
                key,
                CachedResponse {
                    expires_at_ms: now_ms.saturating_add(ttl_ms),
                    body: body.clone(),
                },
            );
        }
        tracing::trace!(
            request_class = ?class,
            request_weight = class.weight(),
            request_url = url,
            "Binance REST request completed through shared gateway"
        );
        Ok(body)
    }

    async fn cached(&self, key: &RestRequestKey, now_ms: i64) -> Option<Vec<u8>> {
        let mut cache = self.cache.lock().await;
        match cache.get(key) {
            Some(entry) if entry.expires_at_ms > now_ms => Some(entry.body.clone()),
            Some(_) => {
                cache.remove(key);
                None
            }
            None => None,
        }
    }
}

pub fn process_shared_gateway() -> Arc<SharedBinanceRestGateway> {
    static GATEWAY: OnceLock<Arc<SharedBinanceRestGateway>> = OnceLock::new();
    Arc::clone(GATEWAY.get_or_init(|| Arc::new(SharedBinanceRestGateway::default())))
}
