#[test]
fn raw_path_collector_has_no_model_or_phase_inputs() {
    let source =
        include_str!("../crates/trading-research/src/bin/ten_minute_path_structure_raw_oos.rs");
    assert!(source.contains("raw T0-to-T0+600"));
    for forbidden in ["path_state", "PathRisk", "PathStructurePhase"] {
        assert!(
            !source.contains(forbidden),
            "unexpected dependency in collector: {forbidden}"
        );
    }
}
