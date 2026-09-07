#[test]
fn one_click_launcher_defaults_to_deribit_and_keeps_binance_explicit() {
    let script = include_str!("../../../scripts/start_btc_options_research.sh");
    assert!(script.contains("SOURCE=\"${BTC_OPTIONS_SOURCE:-deribit}\""));
    assert!(script.contains("btc_options_deribit_research"));
    assert!(script.contains("--source deribit|binance"));
    assert!(script.contains("btc_options_deribit_v1"));
    for unrelated in [
        "start_ten_minute_joint",
        "start_ten_minute_path",
        "start_liquidity",
    ] {
        assert!(!script.contains(unrelated));
    }
}

#[test]
fn deribit_binary_is_research_only_and_exposes_source_health() {
    let source = include_str!("../src/bin/btc_options_deribit_research.rs");
    assert!(source.contains("RESEARCH ONLY · NO TRADE"));
    assert!(source.contains("来源=Deribit"));
    assert!(source.contains("REST年龄"));
    assert!(source.contains("WS年龄"));
    assert!(source.contains("fetch_trade_history"));
}
