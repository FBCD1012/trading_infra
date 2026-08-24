use anyhow::ensure;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct RealizedVariationV1 {
    pub realized_variance: f64,
    pub positive_semivariance: f64,
    pub negative_semivariance: f64,
    pub bipower_variation: f64,
    pub jump_variation: f64,
    pub jump_ratio: f64,
    pub realized_quarticity: f64,
}

pub fn realized_variation(log_returns: &[f64]) -> anyhow::Result<RealizedVariationV1> {
    ensure!(
        log_returns.len() >= 2,
        "realized variation requires at least two returns"
    );
    ensure!(
        log_returns.iter().all(|value| value.is_finite()),
        "realized variation returns must be finite"
    );

    let (
        realized_variance,
        positive_semivariance,
        negative_semivariance,
        bipower_variation,
        jump_variation,
        jump_ratio,
        realized_quarticity,
    ) = trading_core::path_risk_v2_features::realized_variation_from_log_returns(log_returns)?;

    Ok(RealizedVariationV1 {
        realized_variance,
        positive_semivariance,
        negative_semivariance,
        bipower_variation,
        jump_variation,
        jump_ratio,
        realized_quarticity,
    })
}
