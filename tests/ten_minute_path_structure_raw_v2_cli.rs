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

#[test]
fn raw_path_settlement_output_is_operator_readable() {
    let source =
        include_str!("../crates/trading-research/src/bin/ten_minute_path_structure_raw_oos.rs");
    assert!(source.contains("最终方向={}"));
    assert!(source.contains("类别={}"));
    assert!(source.contains("最大上冲={}"));
    assert!(!source.contains("类别={:?}"));
    assert!(!source.contains("上行={:?}"));
    assert!(!source.contains("{:.2?}bps"));
}

#[test]
fn raw_path_live_status_is_compact_enough_for_terminal_animation() {
    let source =
        include_str!("../crates/trading-research/src/bin/ten_minute_path_structure_raw_oos.rs");
    assert!(source.contains("[路径] {}→{} | 剩余{} | 冻结{}/结算{}"));
    assert!(!source.contains("真实轨迹采集中 · 结算倒计时"));
}
