use trading_core::probability_calibration::{SoftCalibrationObservation, soft_calibration_summary};

#[test]
fn shared_soft_calibration_preserves_ece_and_high_confidence_semantics() {
    let rows = [
        SoftCalibrationObservation::new(0.8, 1.0, true),
        SoftCalibrationObservation::new(0.2, 0.0, true),
        SoftCalibrationObservation::new(0.7, 0.5, false),
        SoftCalibrationObservation::new(0.4, 0.0, true),
    ];
    let summary = soft_calibration_summary(&rows, 10, 0.65);
    assert!((summary.ece - 0.25).abs() < 1e-12);
    assert_eq!(summary.high_confidence_events, 3);
    assert_eq!(summary.high_confidence_accuracy, Some(2.0 / 3.0));
    assert_eq!(summary.high_confidence_mean_confidence, Some(2.3 / 3.0));
    assert_eq!(
        summary.high_confidence_wrong_rate,
        summary.high_confidence_accuracy.map(|value| 1.0 - value)
    );
    assert!(summary.intercept.is_some());
    assert!(summary.slope.is_some());
    assert!((summary.intercept.unwrap() - -7.764_730_137_225_563_5).abs() < 1e-12);
    assert!((summary.slope.unwrap() - 9.196_169_615_925_802).abs() < 1e-12);
}

#[test]
fn shared_soft_calibration_returns_empty_optional_statistics() {
    let summary = soft_calibration_summary(&[], 10, 0.65);
    assert_eq!(summary.ece, 0.0);
    assert_eq!(summary.high_confidence_events, 0);
    assert_eq!(summary.high_confidence_accuracy, None);
    assert_eq!(summary.intercept, None);
    assert_eq!(summary.slope, None);
}
