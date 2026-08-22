use serde::{Deserialize, Serialize, ser::SerializeStruct};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SettlementLane {
    TenMinutePricing,
    PolyTwoLeg,
    CrossMarketProbability,
    AlphaContext,
    AlphaPaper,
    Microstructure,
    CrowdEntryForecast,
}

impl SettlementLane {
    pub const ALL: [Self; 7] = [
        Self::TenMinutePricing,
        Self::PolyTwoLeg,
        Self::CrossMarketProbability,
        Self::AlphaContext,
        Self::AlphaPaper,
        Self::Microstructure,
        Self::CrowdEntryForecast,
    ];

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::TenMinutePricing => "ten_minute_pricing",
            Self::PolyTwoLeg => "poly_two_leg",
            Self::CrossMarketProbability => "cross_market_probability",
            Self::AlphaContext => "alpha_context",
            Self::AlphaPaper => "alpha_paper",
            Self::Microstructure => "microstructure",
            Self::CrowdEntryForecast => "crowd_entry_forecast",
        }
    }

    pub fn parse(value: &str) -> anyhow::Result<Self> {
        match value {
            "ten_minute_pricing" => Ok(Self::TenMinutePricing),
            "poly_two_leg" => Ok(Self::PolyTwoLeg),
            "cross_market_probability" => Ok(Self::CrossMarketProbability),
            "alpha_context" => Ok(Self::AlphaContext),
            "alpha_paper" => Ok(Self::AlphaPaper),
            "microstructure" => Ok(Self::Microstructure),
            "crowd_entry_forecast" => Ok(Self::CrowdEntryForecast),
            _ => anyhow::bail!("unknown settlement lane `{value}`"),
        }
    }
}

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
