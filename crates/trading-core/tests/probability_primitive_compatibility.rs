use trading_core::probability_metrics::binary_log_loss;

#[test]
fn binary_log_loss_preserves_soft_labels_and_probability_clipping() {
    assert_eq!(binary_log_loss(0.8, 1.0, 1e-9), -0.8_f64.ln());
    assert_eq!(binary_log_loss(0.2, 0.0, 1e-9), -0.8_f64.ln());
    let probability = 0.8_f64;
    assert_eq!(
        binary_log_loss(probability, 0.25, 1e-9),
        -(0.25 * probability.ln() + 0.75 * (1.0 - probability).ln())
    );
    assert!(binary_log_loss(0.0, 1.0, 1e-9).is_finite());
}
