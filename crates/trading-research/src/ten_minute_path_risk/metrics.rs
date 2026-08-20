use anyhow::ensure;

pub fn pinball_loss(actual: &[f64], predicted: &[f64], quantile: f64) -> anyhow::Result<f64> {
    ensure!(
        !actual.is_empty() && actual.len() == predicted.len(),
        "PathRisk pinball inputs must be non-empty and aligned"
    );
    ensure!(
        quantile.is_finite() && quantile > 0.0 && quantile < 1.0,
        "PathRisk pinball quantile must be inside (0, 1)"
    );
    ensure!(
        actual.iter().all(|value| value.is_finite())
            && predicted.iter().all(|value| value.is_finite()),
        "PathRisk pinball inputs must be finite"
    );
    let total = actual
        .iter()
        .zip(predicted)
        .map(|(actual, predicted)| {
            let residual = actual - predicted;
            if residual >= 0.0 {
                quantile * residual
            } else {
                (1.0 - quantile) * -residual
            }
        })
        .sum::<f64>();
    Ok(total / actual.len() as f64)
}
