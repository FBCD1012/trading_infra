use super::{
    Registration, SettlementEvidence, SettlementId, SettlementTaskDraft, SettlementTraceEvent,
    SettlementTrade, SqliteSettlementStore, StoredSettlementTask,
};

pub struct SettlementKernel {
    store: SqliteSettlementStore,
    observed_trade_batches: u64,
    observed_trade_count: u64,
    latest_aggregate_trade_id: Option<i64>,
}

impl SettlementKernel {
    pub fn new(store: SqliteSettlementStore) -> Self {
        Self {
            store,
            observed_trade_batches: 0,
            observed_trade_count: 0,
            latest_aggregate_trade_id: None,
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

    pub const fn observed_trade_count(&self) -> u64 {
        self.observed_trade_count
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
        if let Some(latest_aggregate_trade_id) = self.latest_aggregate_trade_id {
            trades.retain(|trade| trade.aggregate_trade_id > latest_aggregate_trade_id);
        }
        let mut seen_ids = std::collections::HashSet::with_capacity(trades.len());
        trades.retain(|trade| seen_ids.insert(trade.aggregate_trade_id));
        trades.sort_by(|left, right| {
            left.event_ts_ms
                .cmp(&right.event_ts_ms)
                .then_with(|| left.aggregate_trade_id.cmp(&right.aggregate_trade_id))
        });

        if trades.is_empty() {
            return Ok(Vec::new());
        }
        let latest_aggregate_trade_id = trades
            .iter()
            .map(|trade| trade.aggregate_trade_id)
            .max()
            .expect("non-empty trades have a maximum aggregate trade id");
        let resolved = self.store.observe_trades(&trades)?;
        self.latest_aggregate_trade_id = Some(latest_aggregate_trade_id);
        self.observed_trade_count = self
            .observed_trade_count
            .saturating_add(trades.len() as u64);
        Ok(resolved)
    }
}
