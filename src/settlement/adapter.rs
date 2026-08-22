use std::collections::HashMap;

use anyhow::ensure;

use super::{SettlementEvidence, StoredSettlementResult, StoredSettlementTask};
use crate::config::SettlementLane;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeliveryReceipt {
    pub already_present: bool,
    pub notification: Option<String>,
}

impl DeliveryReceipt {
    pub const fn silent(already_present: bool) -> Self {
        Self {
            already_present,
            notification: None,
        }
    }
}

pub trait SettlementAdapter: Send {
    fn lane(&self) -> SettlementLane;
    fn adapter_version(&self) -> &'static str;
    fn result_version(&self) -> &'static str;

    fn resolve(
        &self,
        task: &StoredSettlementTask,
        evidence: &SettlementEvidence,
    ) -> anyhow::Result<serde_json::Value>;

    fn deliver(&mut self, result: &StoredSettlementResult) -> anyhow::Result<DeliveryReceipt>;
}

#[derive(Default)]
pub struct AdapterRegistry {
    adapters: HashMap<(SettlementLane, String), Box<dyn SettlementAdapter>>,
}

impl AdapterRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn register(&mut self, adapter: Box<dyn SettlementAdapter>) -> anyhow::Result<()> {
        let key = (adapter.lane(), adapter.adapter_version().to_owned());
        ensure!(
            !self.adapters.contains_key(&key),
            "duplicate settlement adapter {}:{}",
            key.0.as_str(),
            key.1
        );
        self.adapters.insert(key, adapter);
        Ok(())
    }

    pub(super) fn get_mut(
        &mut self,
        lane: SettlementLane,
        adapter_version: &str,
    ) -> Option<&mut (dyn SettlementAdapter + '_)> {
        match self.adapters.get_mut(&(lane, adapter_version.to_owned())) {
            Some(adapter) => Some(adapter.as_mut()),
            None => None,
        }
    }
}
