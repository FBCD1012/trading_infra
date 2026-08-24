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

    let realized_variance = log_returns.iter().map(|value| value * value).sum::<f64>();
    let positive_semivariance = log_returns
        .iter()
        .filter(|value| **value > 0.0)
        .map(|value| value * value)
        .sum::<f64>();
    let negative_semivariance = log_returns
        .iter()
        .filter(|value| **value < 0.0)
        .map(|value| value * value)
        .sum::<f64>();
    let bipower_variation = std::f64::consts::FRAC_PI_2
        * log_returns
            .windows(2)
            .map(|pair| pair[0].abs() * pair[1].abs())
            .sum::<f64>();
    let jump_variation = (realized_variance - bipower_variation).max(0.0);
    let jump_ratio = if realized_variance > 0.0 {
        jump_variation / realized_variance
    } else {
        0.0
    };
    let realized_quarticity =
        log_returns.len() as f64 / 3.0 * log_returns.iter().map(|value| value.powi(4)).sum::<f64>();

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
