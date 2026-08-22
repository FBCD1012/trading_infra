use serde::{Deserialize, Serialize, ser::SerializeStruct};

pub use trading_core::settlement::SettlementLane;

/// One-release compatibility shell for the historical `settlement.lanes` mapping.
///
/// Settlement ownership is no longer a runtime decision. Deserialization keeps the
/// seven-field configuration schema readable, but rejects every value except
/// `kernel`; serialization preserves the frozen external shape.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct SettlementLaneModes;

impl Serialize for SettlementLaneModes {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: serde::Serializer,
    {
        let mut lanes = serializer.serialize_struct("SettlementLaneModes", 7)?;
        for lane in SettlementLane::ALL {
            lanes.serialize_field(lane.as_str(), "kernel")?;
        }
        lanes.end()
    }
}

impl<'de> Deserialize<'de> for SettlementLaneModes {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        let lanes = std::collections::BTreeMap::<String, String>::deserialize(deserializer)?;
        for lane in SettlementLane::ALL {
            if lanes
                .get(lane.as_str())
                .is_some_and(|owner| owner != "kernel")
            {
                return Err(serde::de::Error::custom(format!(
                    "settlement.lanes.{} only accepts kernel ownership",
                    lane.as_str()
                )));
            }
        }
        Ok(Self)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct SettlementConfig {
    pub database_path: String,
    pub busy_timeout_ms: u64,
    pub delivery_retry_base_ms: u64,
    pub delivery_retry_max_ms: u64,
    pub retention_days: u64,
    pub maintenance_interval_secs: u64,
    pub cleanup_batch_size: u64,
    pub lanes: SettlementLaneModes,
}

impl Default for SettlementConfig {
    fn default() -> Self {
        Self {
            database_path: "logs/settlement_control_v1.sqlite3".into(),
            busy_timeout_ms: 5_000,
            delivery_retry_base_ms: 100,
            delivery_retry_max_ms: 30_000,
            retention_days: 7,
            maintenance_interval_secs: 300,
            cleanup_batch_size: 1_000,
            lanes: SettlementLaneModes::default(),
        }
    }
}
