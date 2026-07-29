use serde::{Deserialize, Serialize};

use super::SqliteSettlementStore;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SettlementHealth {
    pub pending: u64,
    pub overdue: u64,
    pub retryable_error: u64,
    pub quarantined: u64,
    pub unacknowledged: u64,
    pub degraded: bool,
}

pub fn load_health(store: &SqliteSettlementStore, now_ms: i64) -> anyhow::Result<SettlementHealth> {
    let counts = store.health_counts(now_ms)?;
    Ok(SettlementHealth {
        pending: counts.pending,
        overdue: counts.overdue,
        retryable_error: counts.retryable_error,
        quarantined: counts.quarantined,
        unacknowledged: counts.unacknowledged,
        degraded: false,
    })
}
