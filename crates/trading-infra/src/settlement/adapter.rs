use std::collections::HashMap;

use anyhow::ensure;
use serde::{Serialize, de::DeserializeOwned};

use super::{SettlementEvidence, StoredSettlementResult, StoredSettlementTask};
use trading_core::settlement::SettlementLane;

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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SettlementAdapterContract {
    pub lane: SettlementLane,
    pub adapter_version: &'static str,
    pub result_version: &'static str,
}

impl SettlementAdapterContract {
    pub const fn new(
        lane: SettlementLane,
        adapter_version: &'static str,
        result_version: &'static str,
    ) -> Self {
        Self {
            lane,
            adapter_version,
            result_version,
        }
    }
}

pub trait SettlementAdapter: Send {
    fn contract(&self) -> SettlementAdapterContract;

    fn lane(&self) -> SettlementLane {
        self.contract().lane
    }

    fn adapter_version(&self) -> &'static str {
        self.contract().adapter_version
    }

    fn result_version(&self) -> &'static str {
        self.contract().result_version
    }

    fn resolve(
        &self,
        task: &StoredSettlementTask,
        evidence: &SettlementEvidence,
    ) -> anyhow::Result<serde_json::Value>;

    fn deliver(&mut self, result: &StoredSettlementResult) -> anyhow::Result<DeliveryReceipt>;
}

pub fn resolve_typed_payload<P, R>(
    task: &StoredSettlementTask,
    evidence: &SettlementEvidence,
    resolver: impl FnOnce(&P, &SettlementEvidence) -> anyhow::Result<R>,
) -> anyhow::Result<serde_json::Value>
where
    P: DeserializeOwned,
    R: Serialize,
{
    let payload = task.decode_payload()?;
    Ok(serde_json::to_value(resolver(&payload, evidence)?)?)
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
