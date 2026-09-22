use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    sync::{Arc, OnceLock, Weak},
    time::Duration,
};

use anyhow::Context;
use chrono::Utc;
use reqwest::{Client, StatusCode, header::RETRY_AFTER};
use serde::{Deserialize, Serialize};
use tokio::sync::{Mutex, Notify};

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

    fn remove(&mut self, key: &RestRequestKey) {
        self.pending.remove(key);
    }

    pub fn is_empty(&self) -> bool {
        self.pending.is_empty()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CooldownReason {
    Http429,
    Http418,
}

#[derive(Debug, Clone, Default)]
pub struct RateLimitState {
    cooldown_until_ms: Option<i64>,
    cooldown_reason: Option<CooldownReason>,
    cooldown_first_observed_ms: Option<i64>,
    budget_window_started_ms: Option<i64>,
    consumed_weight: u32,
    reported_weight_1m: u32,
    reported_weight_observed_ms: Option<i64>,
}

impl RateLimitState {
    pub fn observe_cooldown(&mut self, now_ms: i64, duration_ms: i64, reason: CooldownReason) {
        if self
            .cooldown_until_ms
            .is_none_or(|deadline| now_ms >= deadline)
        {
            self.cooldown_first_observed_ms = Some(now_ms);
        } else {
            self.cooldown_first_observed_ms.get_or_insert(now_ms);
        }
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

    pub fn clear_expired_cooldown(&mut self, now_ms: i64) -> bool {
        if self
            .cooldown_until_ms
            .is_some_and(|deadline| now_ms >= deadline)
        {
            self.cooldown_until_ms = None;
            self.cooldown_reason = None;
            self.cooldown_first_observed_ms = None;
            return true;
        }
        false
    }

    pub fn cooldown_until_ms(&self) -> Option<i64> {
        self.cooldown_until_ms
    }

    pub fn cooldown_reason(&self) -> Option<CooldownReason> {
        self.cooldown_reason
    }

    pub fn try_consume_weight(&mut self, now_ms: i64, weight: u32, limit_per_minute: u32) -> bool {
        self.refresh_budget_window(now_ms);
        if self.effective_weight_1m(now_ms).saturating_add(weight) > limit_per_minute {
            return false;
        }
        self.consumed_weight = self.consumed_weight.saturating_add(weight);
        true
    }

    pub fn observe_reported_weight(&mut self, now_ms: i64, reported_weight_1m: u32) {
        self.refresh_budget_window(now_ms);
        let prior_is_fresh = self
            .reported_weight_observed_ms
            .is_some_and(|observed| now_ms.saturating_sub(observed) < 60_000);
        if !prior_is_fresh || reported_weight_1m >= self.reported_weight_1m {
            self.reported_weight_1m = reported_weight_1m;
            self.reported_weight_observed_ms = Some(now_ms);
        }
    }

    fn refresh_budget_window(&mut self, now_ms: i64) {
        let window_expired = self
            .budget_window_started_ms
            .is_none_or(|started| now_ms.saturating_sub(started) >= 60_000);
        if window_expired {
            self.budget_window_started_ms = Some(now_ms);
            self.consumed_weight = 0;
        }
    }

    pub fn consumed_weight(&self) -> u32 {
        self.consumed_weight
    }

    pub fn budget_window_started_ms(&self) -> Option<i64> {
        self.budget_window_started_ms
    }

    pub fn reported_weight_1m(&self, now_ms: i64) -> u32 {
        if self
            .reported_weight_observed_ms
            .is_some_and(|observed| now_ms.saturating_sub(observed) < 60_000)
        {
            self.reported_weight_1m
        } else {
            0
        }
    }

    pub fn reported_weight_observed_ms(&self) -> Option<i64> {
        self.reported_weight_observed_ms
    }

    pub fn effective_weight_1m(&self, now_ms: i64) -> u32 {
        self.consumed_weight.max(self.reported_weight_1m(now_ms))
    }
}

#[derive(Debug, Clone)]
struct CachedResponse {
    expires_at_ms: i64,
    body: Vec<u8>,
}

#[derive(Debug, Default)]
struct SchedulerState {
    queue: GatewayQueue,
    active: bool,
    granted: Option<RestRequestKey>,
    waiters: BTreeMap<RestRequestKey, Arc<Notify>>,
}

#[derive(Debug)]
struct RequestScheduler {
    state: Mutex<SchedulerState>,
}

impl Default for RequestScheduler {
    fn default() -> Self {
        Self {
            state: Mutex::new(SchedulerState::default()),
        }
    }
}

impl RequestScheduler {
    async fn acquire(
        self: &Arc<Self>,
        key: RestRequestKey,
        class: RestRequestClass,
    ) -> SchedulerPermit {
        let notify = Arc::new(Notify::new());
        let mut registration = PendingRegistration {
            scheduler: Arc::clone(self),
            key: key.clone(),
            armed: true,
        };
        {
            let mut state = self.state.lock().await;
            state.queue.enqueue(key.clone(), class);
            state.waiters.insert(key.clone(), Arc::clone(&notify));
            Self::dispatch_next(&mut state);
        }
        loop {
            let notified = notify.notified();
            {
                let mut state = self.state.lock().await;
                if state.granted.as_ref() == Some(&key) {
                    state.granted = None;
                    state.waiters.remove(&key);
                    registration.armed = false;
                    return SchedulerPermit {
                        scheduler: Arc::clone(self),
                    };
                }
            }
            notified.await;
        }
    }

    fn dispatch_next(state: &mut SchedulerState) {
        if state.active {
            return;
        }
        if let Some(next) = state.queue.pop_next() {
            state.active = true;
            state.granted = Some(next.key.clone());
            if let Some(waiter) = state.waiters.get(&next.key) {
                waiter.notify_one();
            }
        }
    }

    async fn release(&self) {
        let mut state = self.state.lock().await;
        state.active = false;
        Self::dispatch_next(&mut state);
    }

    async fn cancel(&self, key: &RestRequestKey) {
        let mut state = self.state.lock().await;
        state.waiters.remove(key);
        state.queue.remove(key);
        if state.granted.as_ref() == Some(key) {
            state.granted = None;
            state.active = false;
            Self::dispatch_next(&mut state);
        }
    }

    async fn queued(&self) -> usize {
        self.state.lock().await.queue.len()
    }
}

#[derive(Debug)]
struct PendingRegistration {
    scheduler: Arc<RequestScheduler>,
    key: RestRequestKey,
    armed: bool,
}

impl Drop for PendingRegistration {
    fn drop(&mut self) {
        if !self.armed {
            return;
        }
        let scheduler = Arc::clone(&self.scheduler);
        let key = self.key.clone();
        tokio::spawn(async move { scheduler.cancel(&key).await });
    }
}

#[derive(Debug)]
struct SchedulerPermit {
    scheduler: Arc<RequestScheduler>,
}

impl Drop for SchedulerPermit {
    fn drop(&mut self) {
        let scheduler = Arc::clone(&self.scheduler);
        tokio::spawn(async move { scheduler.release().await });
    }
}

#[derive(Debug)]
pub struct SharedBinanceRestGateway {
    rate_limit: Mutex<RateLimitState>,
    cache: Mutex<BTreeMap<RestRequestKey, CachedResponse>>,
    key_locks: Mutex<BTreeMap<RestRequestKey, Weak<Mutex<()>>>>,
    scheduler: Arc<RequestScheduler>,
    weight_limit_per_minute: u32,
    maximum_upstream_timeout: Duration,
    persistent_state_path: Option<PathBuf>,
    persistence_error: Mutex<Option<String>>,
    caller_stats: Mutex<BTreeMap<String, CallerGatewayStats>>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GatewayFetch {
    pub body: Vec<u8>,
    pub from_upstream: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct CallerGatewayStats {
    pub upstream_requests: u64,
    pub cache_hits: u64,
    pub estimated_weight: u64,
    pub http_429_count: u64,
    pub http_418_count: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct PersistedCooldownState {
    schema_version: String,
    cooldown_until_ms: Option<i64>,
    cooldown_reason: Option<CooldownReason>,
    cooldown_first_observed_ms: Option<i64>,
}

impl PersistedCooldownState {
    const SCHEMA_VERSION: &'static str = "binance-rest-cooldown.v1";

    fn from_rate_limit(state: &RateLimitState) -> Self {
        Self {
            schema_version: Self::SCHEMA_VERSION.to_string(),
            cooldown_until_ms: state.cooldown_until_ms,
            cooldown_reason: state.cooldown_reason,
            cooldown_first_observed_ms: state.cooldown_first_observed_ms,
        }
    }

    fn load(path: &Path) -> anyhow::Result<Option<Self>> {
        match crate::storage::atomic_json::read::<Self>(path) {
            Ok(state) => {
                anyhow::ensure!(
                    state.schema_version == Self::SCHEMA_VERSION,
                    "unsupported Binance REST cooldown state schema {}",
                    state.schema_version
                );
                Ok(Some(state))
            }
            Err(error)
                if error
                    .downcast_ref::<std::io::Error>()
                    .is_some_and(|source| source.kind() == std::io::ErrorKind::NotFound) =>
            {
                Ok(None)
            }
            Err(error) => Err(error),
        }
    }
}

impl Default for SharedBinanceRestGateway {
    fn default() -> Self {
        Self::with_weight_limit_per_minute(1_200)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SharedGatewayStatus {
    pub cooldown_until_ms: Option<i64>,
    pub cooldown_reason: Option<String>,
    pub cooldown_first_observed_ms: Option<i64>,
    pub cooldown_persistence_error: Option<String>,
    pub cached_responses: usize,
    pub active_request_keys: usize,
    pub queued_requests: usize,
    pub consumed_weight: u32,
    pub reported_weight_1m: u32,
    pub reported_weight_observed_ms: Option<i64>,
    pub effective_weight_1m: u32,
    pub weight_limit_per_minute: u32,
    pub budget_window_started_ms: Option<i64>,
    pub callers: BTreeMap<String, CallerGatewayStats>,
}

impl SharedBinanceRestGateway {
    pub fn with_weight_limit_per_minute(weight_limit_per_minute: u32) -> Self {
        Self::with_policy(weight_limit_per_minute, Duration::from_secs(5))
    }

    pub fn with_policy(weight_limit_per_minute: u32, maximum_upstream_timeout: Duration) -> Self {
        Self {
            rate_limit: Mutex::new(RateLimitState::default()),
            cache: Mutex::new(BTreeMap::new()),
            key_locks: Mutex::new(BTreeMap::new()),
            scheduler: Arc::new(RequestScheduler::default()),
            weight_limit_per_minute: weight_limit_per_minute.max(1),
            maximum_upstream_timeout: maximum_upstream_timeout.max(Duration::from_millis(1)),
            persistent_state_path: None,
            persistence_error: Mutex::new(None),
            caller_stats: Mutex::new(BTreeMap::new()),
        }
    }

    pub fn with_persistent_state(
        weight_limit_per_minute: u32,
        maximum_upstream_timeout: Duration,
        state_path: impl AsRef<Path>,
    ) -> Self {
        let state_path = state_path.as_ref().to_path_buf();
        let now_ms = Utc::now().timestamp_millis();
        let (rate_limit, persistence_error) = match PersistedCooldownState::load(&state_path) {
            Ok(Some(persisted)) => (
                RateLimitState {
                    cooldown_until_ms: persisted.cooldown_until_ms,
                    cooldown_reason: persisted.cooldown_reason,
                    cooldown_first_observed_ms: persisted.cooldown_first_observed_ms,
                    ..RateLimitState::default()
                },
                None,
            ),
            Ok(None) => (RateLimitState::default(), None),
            Err(error) => {
                let mut conservative = RateLimitState::default();
                conservative.observe_cooldown(now_ms, 120_000, CooldownReason::Http429);
                (conservative, Some(format!("{error:#}")))
            }
        };
        Self {
            rate_limit: Mutex::new(rate_limit),
            cache: Mutex::new(BTreeMap::new()),
            key_locks: Mutex::new(BTreeMap::new()),
            scheduler: Arc::new(RequestScheduler::default()),
            weight_limit_per_minute: weight_limit_per_minute.max(1),
            maximum_upstream_timeout: maximum_upstream_timeout.max(Duration::from_millis(1)),
            persistent_state_path: Some(state_path),
            persistence_error: Mutex::new(persistence_error),
            caller_stats: Mutex::new(BTreeMap::new()),
        }
    }

    async fn persist_cooldown(&self, state: &RateLimitState) {
        let Some(path) = self.persistent_state_path.as_deref() else {
            return;
        };
        let persisted = PersistedCooldownState::from_rate_limit(state);
        let error = crate::storage::atomic_json::write_pretty_durable(path, &persisted)
            .err()
            .map(|error| format!("{error:#}"));
        *self.persistence_error.lock().await = error;
    }

    pub async fn status(&self) -> SharedGatewayStatus {
        let now_ms = Utc::now().timestamp_millis();
        let mut rate_limit = self.rate_limit.lock().await;
        if rate_limit.clear_expired_cooldown(now_ms) {
            // Keep the state lock through durable publication so a newer
            // 418/429 cannot be overwritten by this older cleared snapshot.
            self.persist_cooldown(&rate_limit).await;
        }
        let rate_limit_snapshot = rate_limit.clone();
        drop(rate_limit);
        let cooldown_reason = rate_limit_snapshot
            .cooldown_reason()
            .map(|reason| match reason {
                CooldownReason::Http429 => "http_429".to_string(),
                CooldownReason::Http418 => "http_418".to_string(),
            });
        SharedGatewayStatus {
            cooldown_until_ms: rate_limit_snapshot.cooldown_until_ms(),
            cooldown_reason,
            cooldown_first_observed_ms: rate_limit_snapshot.cooldown_first_observed_ms,
            cooldown_persistence_error: self.persistence_error.lock().await.clone(),
            cached_responses: self.cache.lock().await.len(),
            active_request_keys: self
                .key_locks
                .lock()
                .await
                .values()
                .filter(|lock| lock.strong_count() > 0)
                .count(),
            queued_requests: self.scheduler.queued().await,
            consumed_weight: rate_limit_snapshot.consumed_weight(),
            reported_weight_1m: rate_limit_snapshot.reported_weight_1m(now_ms),
            reported_weight_observed_ms: rate_limit_snapshot.reported_weight_observed_ms(),
            effective_weight_1m: rate_limit_snapshot.effective_weight_1m(now_ms),
            weight_limit_per_minute: self.weight_limit_per_minute,
            budget_window_started_ms: rate_limit_snapshot.budget_window_started_ms(),
            callers: self.caller_stats.lock().await.clone(),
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
        self.get_for_caller(
            client,
            url,
            query,
            class,
            cache_ttl,
            request_timeout,
            label,
            "legacy",
        )
        .await
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn get_for_caller(
        &self,
        client: &Client,
        url: &str,
        query: &[(String, String)],
        class: RestRequestClass,
        cache_ttl: Duration,
        request_timeout: Option<Duration>,
        label: &str,
        caller_id: &str,
    ) -> anyhow::Result<Vec<u8>> {
        self.get_for_caller_with_provenance(
            client,
            url,
            query,
            class,
            cache_ttl,
            request_timeout,
            label,
            caller_id,
        )
        .await
        .map(|fetch| fetch.body)
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn get_for_caller_with_provenance(
        &self,
        client: &Client,
        url: &str,
        query: &[(String, String)],
        class: RestRequestClass,
        cache_ttl: Duration,
        request_timeout: Option<Duration>,
        label: &str,
        caller_id: &str,
    ) -> anyhow::Result<GatewayFetch> {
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
            self.record_cache_hit(caller_id).await;
            return Ok(GatewayFetch {
                body,
                from_upstream: false,
            });
        }
        let _scheduler_permit = self.scheduler.acquire(key.clone(), class).await;
        let now_ms = Utc::now().timestamp_millis();
        if let Some(body) = self.cached(&key, now_ms).await {
            self.record_cache_hit(caller_id).await;
            return Ok(GatewayFetch {
                body,
                from_upstream: false,
            });
        }
        {
            let mut rate_limit = self.rate_limit.lock().await;
            if rate_limit.is_blocked(now_ms) {
                anyhow::bail!(
                    "Binance REST global cooldown active until {} after {:?}",
                    rate_limit.cooldown_until_ms().unwrap_or(now_ms),
                    rate_limit.cooldown_reason()
                );
            }
            if !rate_limit.try_consume_weight(now_ms, class.weight(), self.weight_limit_per_minute)
            {
                anyhow::bail!(
                    "Binance REST shared weight budget exhausted: used={}, requested={}, limit={}",
                    rate_limit.consumed_weight(),
                    class.weight(),
                    self.weight_limit_per_minute
                );
            }
        }

        let timeout = request_timeout
            .unwrap_or(self.maximum_upstream_timeout)
            .min(self.maximum_upstream_timeout);
        let request = client.get(url).query(query).timeout(timeout);
        let response = request
            .send()
            .await
            .with_context(|| format!("failed to request {label}"))?;
        let response_now_ms = Utc::now().timestamp_millis();
        let status = response.status();
        let reported_weight_1m = response
            .headers()
            .get("x-mbx-used-weight-1m")
            .and_then(|value| value.to_str().ok())
            .and_then(|value| value.parse::<u32>().ok());
        if let Some(reported_weight_1m) = reported_weight_1m {
            self.rate_limit
                .lock()
                .await
                .observe_reported_weight(response_now_ms, reported_weight_1m);
        }
        self.record_upstream_request(caller_id, class, status).await;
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
            let mut rate_limit = self.rate_limit.lock().await;
            rate_limit.observe_cooldown(
                response_now_ms,
                retry_after.unwrap_or(fallback_ms).max(fallback_ms),
                reason,
            );
            self.persist_cooldown(&rate_limit).await;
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
        Ok(GatewayFetch {
            body,
            from_upstream: true,
        })
    }

    async fn record_cache_hit(&self, caller_id: &str) {
        let mut callers = self.caller_stats.lock().await;
        let stats = callers.entry(caller_id.to_string()).or_default();
        stats.cache_hits = stats.cache_hits.saturating_add(1);
    }

    async fn record_upstream_request(
        &self,
        caller_id: &str,
        class: RestRequestClass,
        status: StatusCode,
    ) {
        let mut callers = self.caller_stats.lock().await;
        let stats = callers.entry(caller_id.to_string()).or_default();
        stats.upstream_requests = stats.upstream_requests.saturating_add(1);
        stats.estimated_weight = stats
            .estimated_weight
            .saturating_add(u64::from(class.weight()));
        if status == StatusCode::TOO_MANY_REQUESTS {
            stats.http_429_count = stats.http_429_count.saturating_add(1);
        } else if status.as_u16() == 418 {
            stats.http_418_count = stats.http_418_count.saturating_add(1);
        }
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

#[cfg(test)]
mod cooldown_tests {
    use super::{CooldownReason, RateLimitState};

    #[test]
    fn expired_cooldown_is_cleared_for_recovery() {
        let mut state = RateLimitState::default();
        state.observe_cooldown(1_000, 5_000, CooldownReason::Http429);
        assert!(state.is_blocked(5_999));
        assert!(state.clear_expired_cooldown(6_000));
        assert!(!state.is_blocked(6_000));
        assert_eq!(state.cooldown_until_ms(), None);
        assert_eq!(state.cooldown_reason(), None);
    }
}
