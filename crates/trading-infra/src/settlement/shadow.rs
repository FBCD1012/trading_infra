use anyhow::ensure;
use serde::{Deserialize, Serialize};

use super::{SettlementId, SqliteSettlementStore};
use trading_core::settlement::SettlementLane;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SettlementCompatibilityContract {
    pub settlement_id: SettlementId,
    pub price: f64,
    pub outcome: String,
    pub lag_ms: i64,
    pub mfe_bps: Option<f64>,
    pub mae_bps: Option<f64>,
}

impl SettlementCompatibilityContract {
    fn validate(&self) -> anyhow::Result<()> {
        ensure!(
            self.price.is_finite() && self.price > 0.0,
            "shadow settlement price must be finite and positive"
        );
        ensure!(self.lag_ms >= 0, "shadow settlement lag is negative");
        ensure!(!self.outcome.trim().is_empty(), "shadow outcome is empty");
        for (label, value) in [("mfe_bps", self.mfe_bps), ("mae_bps", self.mae_bps)] {
            ensure!(
                value.is_none_or(f64::is_finite),
                "shadow {label} must be finite"
            );
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SettlementShadowComparison {
    pub comparison_id: i64,
    pub settlement_id: SettlementId,
    pub lane: SettlementLane,
    pub compared_at_ms: i64,
    pub matched: bool,
    pub legacy_json: serde_json::Value,
    pub kernel_json: serde_json::Value,
    pub diff_json: serde_json::Value,
}

pub fn reconcile_shadow(
    store: &mut SqliteSettlementStore,
    lane: SettlementLane,
    compared_at_ms: i64,
    legacy: &SettlementCompatibilityContract,
    kernel: &SettlementCompatibilityContract,
) -> anyhow::Result<SettlementShadowComparison> {
    legacy.validate()?;
    kernel.validate()?;
    ensure!(
        legacy.settlement_id == kernel.settlement_id,
        "shadow contracts use different settlement ids"
    );
    ensure!(
        legacy
            .settlement_id
            .as_str()
            .starts_with(&format!("{}:", lane.as_str())),
        "shadow settlement id namespace does not match lane"
    );
    ensure!(
        compared_at_ms >= 0,
        "shadow comparison timestamp is negative"
    );

    let legacy_json = serde_json::to_value(legacy)?;
    let kernel_json = serde_json::to_value(kernel)?;
    let mut diff = serde_json::Map::new();
    for field in [
        "settlement_id",
        "price",
        "outcome",
        "lag_ms",
        "mfe_bps",
        "mae_bps",
    ] {
        let legacy_value = legacy_json.get(field).cloned().unwrap_or_default();
        let kernel_value = kernel_json.get(field).cloned().unwrap_or_default();
        if legacy_value != kernel_value {
            diff.insert(
                field.into(),
                serde_json::json!({
                    "legacy": legacy_value,
                    "kernel": kernel_value,
                }),
            );
        }
    }
    store.insert_shadow_comparison(
        &legacy.settlement_id,
        lane,
        compared_at_ms,
        &legacy_json,
        &kernel_json,
        &serde_json::Value::Object(diff),
    )
}
