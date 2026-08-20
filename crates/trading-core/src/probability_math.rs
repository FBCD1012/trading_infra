/// Numerically stable logistic transform without input clipping.
#[inline]
pub fn stable_sigmoid(value: f64) -> f64 {
    if value >= 0.0 {
        1.0 / (1.0 + (-value).exp())
    } else {
        let exponential = value.exp();
        exponential / (1.0 + exponential)
    }
}

/// Logistic transform using the historical M0/M2 ±35 logit contract.
#[inline]
pub fn sigmoid_clamped_35(value: f64) -> f64 {
    stable_sigmoid(value.clamp(-35.0, 35.0))
}
