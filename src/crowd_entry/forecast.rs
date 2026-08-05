use anyhow::ensure;
use serde::{Deserialize, Serialize};

use crate::crowd_entry::probability::CrowdProbabilitiesV1;

const WINDOW_MS: i64 = crate::event_contract::SETTLEMENT_HORIZON_SECS as i64 * 1_000;

pub fn window_start_ms(timestamp_ms: i64) -> i64 {
    timestamp_ms.div_euclid(WINDOW_MS) * WINDOW_MS
}

pub fn window_target_ms(signal_ts_ms: i64) -> i64 {
    window_start_ms(signal_ts_ms) + WINDOW_MS
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ForecastDirection {
    Long,
    Short,
}

impl ForecastDirection {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Long => "long",
            Self::Short => "short",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ForecastState {
    Watching,
    Conflict,
    Registered,
    Settled,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ZoneSource {
    Round,
    HalfRound,
    RangeHigh,
    RangeLow,
    WindowHigh,
    WindowLow,
    VolumePoc,
    VolumeValueHigh,
    VolumeValueLow,
    HighVolumeNode,
}

impl ZoneSource {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Round => "round",
            Self::HalfRound => "half_round",
            Self::RangeHigh => "range_high",
            Self::RangeLow => "range_low",
            Self::WindowHigh => "window_high",
            Self::WindowLow => "window_low",
            Self::VolumePoc => "volume_poc",
            Self::VolumeValueHigh => "volume_value_high",
            Self::VolumeValueLow => "volume_value_low",
            Self::HighVolumeNode => "high_volume_node",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct ZoneBand {
    pub center: f64,
    pub lower: f64,
    pub upper: f64,
    bucket: i64,
    width_units: i64,
}

impl ZoneBand {
    pub fn normalized(center: f64, half_width_bps: f64) -> anyhow::Result<Self> {
        ensure!(center.is_finite() && center > 0.0, "zone center is invalid");
        ensure!(
            half_width_bps.is_finite() && half_width_bps > 0.0 && half_width_bps < 5_000.0,
            "zone half width is invalid"
        );
        let step = (1.0 + half_width_bps * 2.0 / 10_000.0).ln();
        let bucket = (center.ln() / step).round() as i64;
        let normalized_center = ((bucket as f64) * step).exp();
        let half_width_ratio = half_width_bps / 10_000.0;
        Ok(Self {
            center: normalized_center,
            lower: normalized_center * (1.0 - half_width_ratio),
            upper: normalized_center * (1.0 + half_width_ratio),
            bucket,
            width_units: (half_width_bps * 1_000.0).round() as i64,
        })
    }

    pub fn id_component(self) -> String {
        format!("{}:{}", self.bucket, self.width_units)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct ZoneId(String);

impl ZoneId {
    pub fn new(window_start_ms: i64, band: ZoneBand, source: ZoneSource) -> anyhow::Result<Self> {
        ensure!(window_start_ms >= 0, "zone window start is negative");
        Ok(Self(format!(
            "{}:{}:{}",
            window_start_ms,
            source.as_str(),
            band.id_component()
        )))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct ForecastId(String);

impl ForecastId {
    pub fn new(zone_id: &ZoneId, direction: ForecastDirection) -> Self {
        Self(format!("{}:{}", zone_id.as_str(), direction.as_str()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ForecastDraft {
    pub forecast_id: ForecastId,
    pub zone_id: ZoneId,
    pub zone: ZoneBand,
    pub sources: Vec<ZoneSource>,
    pub direction: ForecastDirection,
    pub crowd_probabilities: CrowdProbabilitiesV1,
    pub signal_ts_ms: i64,
    pub window_start_ms: i64,
    pub target_ts_ms: i64,
    pub entry_price: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RegisteredForecast {
    pub draft: ForecastDraft,
    pub state: ForecastState,
    pub best_price: f64,
    pub worst_price: f64,
}

#[cfg(test)]
mod tests {
    use super::{ForecastDirection, ForecastId, ZoneBand, ZoneId, ZoneSource};

    #[test]
    fn zone_and_forecast_identity_are_stable() {
        let zone = ZoneBand::normalized(100_000.0, 5.0).unwrap();
        let zone_id = ZoneId::new(1_000, zone, ZoneSource::Round).unwrap();
        let forecast_id = ForecastId::new(&zone_id, ForecastDirection::Long);

        assert!(forecast_id.as_str().ends_with(":long"));
    }
}
