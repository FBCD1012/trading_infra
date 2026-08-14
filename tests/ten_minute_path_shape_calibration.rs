use std::collections::BTreeSet;

use trading_system::research::ten_minute_path_risk::{
    ExcursionCalibrationSample, PathRiskStructuralFold, fit_excursion_calibration_offsets,
    plan_path_shape_calibration_slice,
};

#[test]
fn calibration_primitives_keep_trailing_calibration_isolated() {
    let training_windows = (0..20)
        .map(|index| format!("window-{index:02}"))
        .collect::<BTreeSet<_>>();
    let outer = PathRiskStructuralFold {
        fold_index: 0,
        training_windows,
        embargoed_windows: ["window-20".to_string()].into_iter().collect(),
        validation_windows: (21..26).map(|index| format!("window-{index:02}")).collect(),
        training_through_ms: 20,
        validation_from_ms: 22,
        validation_through_ms: 26,
    };

    let slice = plan_path_shape_calibration_slice(&outer, 0.20, 4, 1).unwrap();

    assert_eq!(slice.base_training_windows.len(), 15);
    assert_eq!(slice.calibration_embargo_windows.len(), 1);
    assert_eq!(slice.calibration_windows.len(), 4);
    assert_eq!(slice.outer_validation_windows, outer.validation_windows);
    let roles = [
        &slice.base_training_windows,
        &slice.calibration_embargo_windows,
        &slice.calibration_windows,
        &slice.outer_validation_windows,
    ];
    assert!(roles.iter().enumerate().all(|(index, windows)| {
        roles[index + 1..]
            .iter()
            .all(|other| windows.is_disjoint(other))
    }));
    assert!(
        slice.base_training_windows.iter().max() < slice.calibration_embargo_windows.iter().min()
    );
    assert!(
        slice.calibration_embargo_windows.iter().max() < slice.calibration_windows.iter().min()
    );
}

#[test]
fn calibration_primitives_fit_exact_residual_quantiles() {
    let samples = (1..=5)
        .map(|actual| ExcursionCalibrationSample {
            actual_upper_bps: actual as f64,
            actual_lower_bps: actual as f64 + 1.0,
            predicted_upper_bps: [1.0, 2.0, 3.0],
            predicted_lower_bps: [2.0, 3.0, 4.0],
        })
        .collect::<Vec<_>>();

    let offsets = fit_excursion_calibration_offsets(&samples).unwrap();

    assert_eq!(offsets.upper[0], 2.0);
    assert!((offsets.upper[1] - 2.2).abs() < 1e-12);
    assert!((offsets.upper[2] - 1.8).abs() < 1e-12);
    assert_eq!(offsets.lower[0], 2.0);
    assert!((offsets.lower[1] - 2.2).abs() < 1e-12);
    assert!((offsets.lower[2] - 1.8).abs() < 1e-12);
}
