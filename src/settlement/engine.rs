use super::{
    Registration, SettlementEvidence, SettlementId, SettlementTaskDraft, SettlementTraceEvent,
    SettlementTrade, SqliteSettlementStore, StoredSettlementTask,
};

pub struct SettlementKernel {
    store: SqliteSettlementStore,
    observed_trade_batches: u64,
}

impl SettlementKernel {
    pub fn new(store: SqliteSettlementStore) -> Self {
        Self {
            store,
            observed_trade_batches: 0,
        }
    }

    pub fn store(&self) -> &SqliteSettlementStore {
        &self.store
    }

    pub fn store_mut(&mut self) -> &mut SqliteSettlementStore {
        &mut self.store
    }

    pub const fn observed_trade_batches(&self) -> u64 {
        self.observed_trade_batches
    }

    pub fn register(
        &mut self,
        task: &SettlementTaskDraft,
        now_ms: i64,
    ) -> anyhow::Result<Registration> {
        self.store.register(task, now_ms)
    }

    pub fn task(
        &self,
        settlement_id: &SettlementId,
    ) -> anyhow::Result<Option<StoredSettlementTask>> {
        self.store.task(settlement_id)
    }

    pub fn evidence(
        &self,
        settlement_id: &SettlementId,
    ) -> anyhow::Result<Option<SettlementEvidence>> {
        self.store.evidence(settlement_id)
    }

    pub fn trace(&self, id: &str) -> anyhow::Result<Vec<SettlementTraceEvent>> {
        self.store.trace(id)
    }

    pub fn observe_trades(
        &mut self,
        trades: impl IntoIterator<Item = SettlementTrade>,
    ) -> anyhow::Result<Vec<SettlementEvidence>> {
        let mut trades = trades.into_iter().collect::<Vec<_>>();
        for trade in &trades {
            trade.validate()?;
        }
        self.observed_trade_batches = self.observed_trade_batches.saturating_add(1);
        trades.sort_by(|left, right| {
            left.event_ts_ms
                .cmp(&right.event_ts_ms)
                .then_with(|| left.aggregate_trade_id.cmp(&right.aggregate_trade_id))
        });

        let mut resolved = Vec::new();
        for trade in &trades {
            let tasks = self.store.armed_tasks_at(trade.event_ts_ms)?;
            for task in tasks {
                if let Some(evidence) = self
                    .store
                    .observe_trade_for_task(&task.settlement_id, trade)?
                {
                    resolved.push(evidence);
                }
            }
        }
        Ok(resolved)
    }
}
