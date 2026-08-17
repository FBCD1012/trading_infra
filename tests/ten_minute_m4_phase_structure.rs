use trading_system::research::ten_minute_m4::M4PhaseStructure;

#[test]
fn feature_recipes_are_strictly_nested() {
    assert_eq!(
        M4PhaseStructure::Shared.active_feature_indices(),
        &[0, 1, 5]
    );
    assert_eq!(
        M4PhaseStructure::PhaseIntercept.active_feature_indices(),
        &[0, 1, 2, 5]
    );
    assert_eq!(
        M4PhaseStructure::PhaseInterceptZSlope.active_feature_indices(),
        &[0, 1, 2, 3, 5]
    );
    assert_eq!(M4PhaseStructure::Shared.name(), "shared");
    assert_eq!(
        M4PhaseStructure::PhaseIntercept.name(),
        "phase_intercept"
    );
    assert_eq!(
        M4PhaseStructure::PhaseInterceptZSlope.name(),
        "phase_intercept_z_slope"
    );
}
