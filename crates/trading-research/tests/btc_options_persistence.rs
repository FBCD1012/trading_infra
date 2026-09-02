use std::fs;
use trading_research::btc_options::{
    BtcOptionContractV1, BtcOptionQuoteV1, OptionTypeV1,
    analysis::BtcOptionsPortraitV1,
    persistence::{BtcOptionsRecorder, BtcOptionsRecorderConfig},
};

fn root() -> std::path::PathBuf {
    std::env::temp_dir().join(format!(
        "btc-options-persistence-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ))
}

#[test]
fn atomically_persists_catalogue_and_recovers_state() {
    let root = root();
    let config = BtcOptionsRecorderConfig {
        root: root.clone(),
        run_id: "run-1".into(),
        config_hash: "abc".into(),
        minimum_free_bytes: 1,
        available_bytes_override: Some(u64::MAX),
    };
    let mut recorder = BtcOptionsRecorder::open(config.clone()).unwrap();
    let rows = vec![BtcOptionContractV1 {
        schema_version: "btc_option_contract.v1".into(),
        symbol: "BTC-X-C".into(),
        underlying: "BTCUSDT".into(),
        expiry_ms: 20_000,
        strike: 80_000.0,
        option_type: OptionTypeV1::Call,
        status: "TRADING".into(),
    }];
    recorder.replace_catalogue(10_000, &rows).unwrap();
    recorder
        .append_portrait(&BtcOptionsPortraitV1::empty(10_000))
        .unwrap();
    assert!(root.join("catalogue.v1.json").exists());
    assert_eq!(
        fs::read_to_string(root.join("portraits.v1.jsonl"))
            .unwrap()
            .lines()
            .count(),
        1
    );
    drop(recorder);
    let recovered = BtcOptionsRecorder::open(config).unwrap();
    assert_eq!(recovered.state().portrait_rows, 1);
    fs::remove_dir_all(root).ok();
}

#[test]
fn low_disk_pauses_only_new_research_rows() {
    let root = root();
    let config = BtcOptionsRecorderConfig {
        root: root.clone(),
        run_id: "run-low".into(),
        config_hash: "def".into(),
        minimum_free_bytes: 100,
        available_bytes_override: Some(99),
    };
    let mut recorder = BtcOptionsRecorder::open(config).unwrap();
    let quote = BtcOptionQuoteV1 {
        schema_version: "btc_option_quote.v1".into(),
        symbol: "BTC-X-C".into(),
        event_time_ms: 10_000,
        received_time_ms: 10_001,
        underlying_price: None,
        mark_price: None,
        bid_price: None,
        bid_quantity: None,
        ask_price: None,
        ask_quantity: None,
        mark_iv: None,
        bid_iv: None,
        ask_iv: None,
        delta: None,
        gamma: None,
        theta: None,
        vega: None,
        open_interest: None,
        volume: None,
    };
    assert!(!recorder.append_quotes(&[quote]).unwrap());
    assert!(recorder.state().persistence_paused_low_disk);
    assert!(!root.join("raw").exists());
    fs::remove_dir_all(root).ok();
}
