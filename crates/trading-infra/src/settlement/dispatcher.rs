use super::{
    AdapterRegistry, DeliveryReceipt, SqliteSettlementStore, StoredSettlementResult,
    StoredSettlementTask,
};

pub struct SettlementDispatcher {
    store: SqliteSettlementStore,
    registry: AdapterRegistry,
    retry_base_ms: u64,
    retry_max_ms: u64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct SettlementDispatchReport {
    pub notifications: Vec<String>,
    pub acknowledged_results: Vec<StoredSettlementResult>,
}

impl SettlementDispatcher {
    pub fn new(
        store: SqliteSettlementStore,
        registry: AdapterRegistry,
        retry_base_ms: u64,
        retry_max_ms: u64,
    ) -> Self {
        Self {
            store,
            registry,
            retry_base_ms,
            retry_max_ms,
        }
    }

    pub fn store(&self) -> &SqliteSettlementStore {
        &self.store
    }

    pub fn store_mut(&mut self) -> &mut SqliteSettlementStore {
        &mut self.store
    }

    pub fn dispatch_due(&mut self, now_ms: i64) -> anyhow::Result<Vec<String>> {
        Ok(self.dispatch_due_report(now_ms)?.notifications)
    }

    pub fn dispatch_due_report(&mut self, now_ms: i64) -> anyhow::Result<SettlementDispatchReport> {
        let unresolved = self.store.tasks_without_result_due(now_ms)?;
        for (task, evidence) in unresolved {
            let resolution = match self.adapter_mut(&task) {
                Some(adapter) => {
                    let result_version = adapter.result_version().to_owned();
                    adapter
                        .resolve(&task, &evidence)
                        .map(|result_json| (result_version, result_json))
                }
                None => {
                    self.store.quarantine(
                        &task.settlement_id,
                        now_ms,
                        &format!(
                            "missing settlement adapter {}:{}",
                            task.lane.as_str(),
                            task.adapter_version
                        ),
                    )?;
                    continue;
                }
            };
            match resolution {
                Ok((result_version, result_json)) => {
                    self.store.persist_result(
                        &task.settlement_id,
                        &result_version,
                        &result_json,
                        now_ms,
                    )?;
                }
                Err(error) => {
                    let next_retry_ts_ms = self.next_retry_at(now_ms, task.retry_count);
                    self.store.record_retryable_error(
                        &task.settlement_id,
                        now_ms,
                        next_retry_ts_ms,
                        &format!("resolver failed: {error:#}"),
                        "resolver_retry_scheduled",
                    )?;
                }
            }
        }

        let mut notifications = Vec::new();
        let mut acknowledged_results = Vec::new();
        for (task, result) in self.store.unacknowledged_results_due(now_ms)? {
            let delivery = match self.adapter_mut(&task) {
                Some(adapter) => adapter.deliver(&result),
                None => {
                    self.store.quarantine(
                        &task.settlement_id,
                        now_ms,
                        &format!(
                            "missing settlement adapter {}:{}",
                            task.lane.as_str(),
                            task.adapter_version
                        ),
                    )?;
                    continue;
                }
            };
            match delivery {
                Ok(receipt) => {
                    self.store
                        .record_delivery_success(&task.settlement_id, now_ms, &receipt)?;
                    if let Some(notification) = receipt.notification {
                        notifications.push(notification);
                    }
                    acknowledged_results.push(result);
                }
                Err(error) => {
                    let next_retry_ts_ms = self.next_retry_at(now_ms, task.retry_count);
                    self.store.record_delivery_failure(
                        &task.settlement_id,
                        now_ms,
                        next_retry_ts_ms,
                        &format!("{error:#}"),
                    )?;
                }
            }
        }
        Ok(SettlementDispatchReport {
            notifications,
            acknowledged_results,
        })
    }

    fn adapter_mut(
        &mut self,
        task: &StoredSettlementTask,
    ) -> Option<&mut (dyn super::SettlementAdapter + '_)> {
        self.registry.get_mut(task.lane, &task.adapter_version)
    }

    fn next_retry_at(&self, now_ms: i64, retry_count: u32) -> i64 {
        let shift = retry_count.min(62);
        let multiplier = 1_u64.checked_shl(shift).unwrap_or(u64::MAX);
        let delay = self
            .retry_base_ms
            .saturating_mul(multiplier)
            .min(self.retry_max_ms);
        now_ms.saturating_add(i64::try_from(delay).unwrap_or(i64::MAX))
    }
}

#[allow(dead_code)]
fn _contract_types(_: DeliveryReceipt, _: StoredSettlementResult) {}
