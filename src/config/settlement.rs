use serde::{Deserialize, Serialize};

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

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SettlementLaneMode {
    Legacy,
    Shadow,
    #[default]
    Kernel,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct SettlementLaneModes {
    #[serde(default)]
    pub ten_minute_pricing: SettlementLaneMode,
    #[serde(default)]
    pub poly_two_leg: SettlementLaneMode,
    #[serde(default)]
    pub cross_market_probability: SettlementLaneMode,
    #[serde(default)]
    pub alpha_context: SettlementLaneMode,
    #[serde(default)]
    pub alpha_paper: SettlementLaneMode,
    #[serde(default)]
    pub microstructure: SettlementLaneMode,
    #[serde(default)]
    pub crowd_entry_forecast: SettlementLaneMode,
}

impl SettlementLaneModes {
    pub const fn mode(&self, lane: SettlementLane) -> SettlementLaneMode {
        match lane {
            SettlementLane::TenMinutePricing => self.ten_minute_pricing,
            SettlementLane::PolyTwoLeg => self.poly_two_leg,
            SettlementLane::CrossMarketProbability => self.cross_market_probability,
            SettlementLane::AlphaContext => self.alpha_context,
            SettlementLane::AlphaPaper => self.alpha_paper,
            SettlementLane::Microstructure => self.microstructure,
            SettlementLane::CrowdEntryForecast => self.crowd_entry_forecast,
        }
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

impl SettlementConfig {
    pub const fn mode(&self, lane: SettlementLane) -> SettlementLaneMode {
        self.lanes.mode(lane)
    }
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
