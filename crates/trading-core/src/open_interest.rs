use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

pub const OPEN_INTEREST_CONTRACT_VERSION: u32 = 1;

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum OpenInterestAvailabilityV1 {
    Healthy,
    DegradedUsable,
    #[default]
    Unavailable,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum OpenInterestErrorKindV1 {
    Timeout,
    RateLimited,
    IpBanned,
    Upstream,
    Request,
    Decode,
    InvalidValue,
    Unknown,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct OpenInterestSnapshotV1 {
    #[serde(default)]
    pub contract_version: u32,
    #[serde(default)]
    pub availability: OpenInterestAvailabilityV1,
    #[serde(default)]
    pub value: Option<f64>,
    #[serde(default)]
    pub observed_at: Option<DateTime<Utc>>,
    #[serde(default)]
    pub age_ms: Option<i64>,
    #[serde(default)]
    pub fresh: bool,
    #[serde(default)]
    pub last_error: Option<String>,
    #[serde(default)]
    pub last_error_kind: Option<OpenInterestErrorKindV1>,
    #[serde(default)]
    pub last_attempt_at: Option<DateTime<Utc>>,
    #[serde(default)]
    pub last_success_at: Option<DateTime<Utc>>,
    #[serde(default)]
    pub last_refresh_latency_ms: Option<u64>,
    #[serde(default)]
    pub last_attempts: usize,
    #[serde(default)]
    pub consecutive_failures: u64,
}

impl Default for OpenInterestSnapshotV1 {
    fn default() -> Self {
        Self {
            contract_version: OPEN_INTEREST_CONTRACT_VERSION,
            availability: OpenInterestAvailabilityV1::Unavailable,
            value: None,
            observed_at: None,
            age_ms: None,
            fresh: false,
            last_error: None,
            last_error_kind: None,
            last_attempt_at: None,
            last_success_at: None,
            last_refresh_latency_ms: None,
            last_attempts: 0,
            consecutive_failures: 0,
        }
    }
}
