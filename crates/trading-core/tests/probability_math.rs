use trading_core::probability_math::{sigmoid_clamped_35, stable_sigmoid};

#[test]
fn stable_sigmoid_preserves_both_numerically_stable_branches() {
    for value in [-1_000.0_f64, -2.5, 0.0, 2.5, 1_000.0] {
        let expected = if value >= 0.0 {
            1.0 / (1.0 + (-value).exp())
        } else {
            let exponential = value.exp();
            exponential / (1.0 + exponential)
        };
        assert_eq!(stable_sigmoid(value).to_bits(), expected.to_bits());
    }
}

#[test]
fn clamped_sigmoid_applies_the_existing_plus_or_minus_35_contract() {
    for value in [-1_000.0_f64, -35.0, -2.5, 0.0, 2.5, 35.0, 1_000.0] {
        let clamped = value.clamp(-35.0, 35.0);
        let expected = if clamped >= 0.0 {
            1.0 / (1.0 + (-clamped).exp())
        } else {
            let exponential = clamped.exp();
            exponential / (1.0 + exponential)
        };
        assert_eq!(sigmoid_clamped_35(value).to_bits(), expected.to_bits());
    }
}
