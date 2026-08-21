use anyhow::ensure;
use serde::{Deserialize, Serialize};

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
