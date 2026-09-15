use flate2::read::MultiGzDecoder;
use std::fs;
use std::io::Read;
use std::sync::atomic::{AtomicU64, Ordering};
use trading_research::btc_options::{
    BtcOptionContractV1, BtcOptionLargeTradeWindowV1, BtcOptionQuoteV1, BtcOptionTradeV1,
    LargeTradeClassV1, LargeTradeReasonV1, LargeTradeSourceV1, OptionTypeV1,
    analysis::BtcOptionsPortraitV1,
    persistence::{BtcOptionsRecorder, BtcOptionsRecorderConfig},
};

fn root() -> std::path::PathBuf {
    static NEXT_ROOT: AtomicU64 = AtomicU64::new(0);
    std::env::temp_dir().join(format!(
        "btc-options-persistence-{}-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos(),
        NEXT_ROOT.fetch_add(1, Ordering::Relaxed)
    ))
}

#[test]
fn persists_raw_large_trade_facts_and_window_summaries() {
    let root = root();
    let config = BtcOptionsRecorderConfig {
        root: root.clone(),
        venue: "deribit".into(),
        run_id: "run-trades".into(),
        config_hash: "trade-policy".into(),
        minimum_free_bytes: 1,
        available_bytes_override: Some(u64::MAX),
    };
    let mut recorder = BtcOptionsRecorder::open(config.clone()).unwrap();
    let trade = BtcOptionTradeV1 {
        schema_version: "btc_option_trade.v1".into(),
        source: LargeTradeSourceV1::OfficialBlock,
        exchange_id: 101,
        trade_id: 7,
        symbol: "BTC-260925-80000-C".into(),
        trade_time_ms: 1_788_331_620_123,
        event_time_ms: None,
        received_time_ms: 1_788_331_620_200,
        price: 1_000.0,
        signed_quantity: 2.0,
        premium_notional_usdt: 2_000.0,
        side: Some(1),
        option_type: OptionTypeV1::Call,
        expiry_ms: 1_800_000_000_000,
        strike: 80_000.0,
        underlying_price: Some(80_000.0),
        delta: Some(0.5),
        classification: LargeTradeClassV1::OfficialBlock,
        reason: LargeTradeReasonV1::OfficialBlockSource,
        reference_sample_count: 0,
        reference_quantile_usdt: None,
    };
    assert!(recorder.is_trade_new(&trade));
    assert!(recorder.append_trades(&[trade.clone()]).unwrap());
    assert!(!recorder.is_trade_new(&trade));
    let summary = BtcOptionLargeTradeWindowV1 {
        schema_version: "btc_option_large_trade_window.v1".into(),
        window_start_ms: 1_788_331_200_000,
        window_end_ms: 1_788_331_800_000,
        raw_trade_count: 1,
        unresolved_trade_count: 0,
        official_block_count: 1,
        empirical_large_count: 0,
        call_buy_count: 1,
        call_sell_count: 0,
        put_buy_count: 0,
        put_sell_count: 0,
        unresolved_side_count: 0,
        large_premium_notional_usdt: 2_000.0,
        signed_delta_notional_usdt: Some(80_000.0),
        missing_delta_count: 0,
    };
    assert!(recorder.append_large_trade_window(&summary).unwrap());
    assert_eq!(recorder.state().raw_trade_rows, 1);
    assert_eq!(recorder.state().official_block_rows, 1);
    assert_eq!(recorder.state().large_trade_window_rows, 1);
    assert_eq!(recorder.state().venue, "deribit");

    let raw_path = fs::read_dir(root.join("raw/trades"))
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    let mut decoded = String::new();
    MultiGzDecoder::new(fs::File::open(raw_path).unwrap())
        .read_to_string(&mut decoded)
        .unwrap();
    assert!(decoded.contains("btc_option_trade.v1"));
    assert_eq!(
        fs::read_to_string(root.join("large_trade_windows.v1.jsonl"))
            .unwrap()
            .lines()
            .count(),
        1
    );
    drop(recorder);
    let recovered = BtcOptionsRecorder::open(config).unwrap();
    assert_eq!(recovered.state().raw_trade_rows, 1);
    assert!(!recovered.is_trade_new(&trade));
    fs::remove_dir_all(root).ok();
}

#[test]
fn atomically_persists_catalogue_and_recovers_state() {
    let root = root();
    let config = BtcOptionsRecorderConfig {
        root: root.clone(),
        venue: "deribit".into(),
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
    assert!(
        fs::read_to_string(root.join("catalogue.v1.json"))
            .unwrap()
            .contains("\"venue\": \"deribit\"")
    );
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
        venue: "deribit".into(),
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
