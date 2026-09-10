use std::collections::BTreeMap;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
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
        if self.cooldown_until_ms.is_none_or(|current| proposed > current) {
            self.cooldown_until_ms = Some(proposed);
            self.cooldown_reason = Some(reason);
        }
    }

    pub fn is_blocked(&self, now_ms: i64) -> bool {
        self.cooldown_until_ms.is_some_and(|deadline| now_ms < deadline)
    }

    pub fn cooldown_until_ms(&self) -> Option<i64> {
        self.cooldown_until_ms
    }

    pub fn cooldown_reason(&self) -> Option<CooldownReason> {
        self.cooldown_reason
    }
}
