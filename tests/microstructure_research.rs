use std::{fs, path::PathBuf};

use trading_system::research::microstructure::{
    HistoricalMicrostructureCache, HistoricalMicrostructureMinute, MicrostructureSourceCoverage,
    directional_factors,
};
use trading_system::types::MarketDirection;

fn minute(ts: i64) -> HistoricalMicrostructureMinute {
    HistoricalMicrostructureMinute {
        ts,
        taker_buy_base: 12.0,
        taker_sell_base: 8.0,
        cvd_delta_base: 4.0,
        open_interest: Some(100_000.0),
        open_interest_change: Some(100.0),
        long_liquidation_10m_usdt: None,
        short_liquidation_10m_usdt: None,
        liquidation_events_10m: None,
        bid_depth_notional: None,
        ask_depth_notional: None,
        depth_imbalance: None,
        depth_samples: None,
        coverage: MicrostructureSourceCoverage {
            cvd: true,
            open_interest: true,
            liquidation: false,
            orderbook_depth: false,
        },
    }
}

fn temp_path(name: &str) -> PathBuf {
    std::env::temp_dir().join(format!(
        "trading-system-{name}-{}-{}.jsonl",
        std::process::id(),
        chrono::Utc::now().timestamp_nanos_opt().unwrap_or_default()
    ))
}

#[test]
fn microstructure_cache_sorts_and_deduplicates_minutes() {
    let path = temp_path("microstructure-cache");
    let later = minute(120_000);
    let mut replacement = minute(60_000);
    replacement.cvd_delta_base = -3.0;
    let rows = [
        serde_json::to_string(&later).unwrap(),
        serde_json::to_string(&minute(60_000)).unwrap(),
        serde_json::to_string(&replacement).unwrap(),
    ]
    .join("\n");
    fs::write(&path, format!("{rows}\n")).unwrap();

    let cache = HistoricalMicrostructureCache::load_jsonl(&path).unwrap();

    assert_eq!(cache.len(), 2);
    assert_eq!(cache.records()[0].ts, 60_000);
    assert_eq!(cache.records()[0].cvd_delta_base, -3.0);
    assert_eq!(cache.records()[1].ts, 120_000);
    fs::remove_file(path).unwrap();
}

#[test]
fn missing_liquidation_and_depth_remain_missing_after_round_trip() {
    let encoded = serde_json::to_string(&minute(60_000)).unwrap();
    let decoded: HistoricalMicrostructureMinute = serde_json::from_str(&encoded).unwrap();

    assert_eq!(decoded.long_liquidation_10m_usdt, None);
    assert_eq!(decoded.short_liquidation_10m_usdt, None);
    assert_eq!(decoded.depth_imbalance, None);
    assert!(!decoded.coverage.liquidation);
    assert!(!decoded.coverage.orderbook_depth);
}

#[test]
fn asof_lookup_never_uses_future_data_and_enforces_freshness() {
    let cache = HistoricalMicrostructureCache::from_records(vec![
        minute(60_000),
        minute(120_000),
        minute(180_000),
    ]);

    assert_eq!(cache.asof(119_999, 60_000).unwrap().ts, 60_000);
    assert_eq!(cache.asof(120_000, 60_000).unwrap().ts, 120_000);
    assert!(cache.asof(59_999, 60_000).is_none());
    assert!(cache.asof(121_000, 500).is_none());
}

#[test]
fn directional_factors_keep_alignment_and_availability_separate() {
    let mut record = minute(60_000);
    record.open_interest_change = Some(250.0);
    record.depth_imbalance = Some(-0.35);
    record.coverage.orderbook_depth = true;
    record.long_liquidation_10m_usdt = Some(1_000_000.0);
    record.short_liquidation_10m_usdt = Some(100_000.0);
    record.liquidation_events_10m = Some(4);
    record.coverage.liquidation = true;

    let long = directional_factors(&record, MarketDirection::Long);
    let short = directional_factors(&record, MarketDirection::Short);

    assert_eq!(long.cvd_aligned, Some(true));
    assert_eq!(long.depth_aligned, Some(false));
    assert_eq!(long.liquidation_aligned, Some(false));
    assert_eq!(short.cvd_aligned, Some(false));
    assert_eq!(short.depth_aligned, Some(true));
    assert_eq!(short.liquidation_aligned, Some(true));
    assert_eq!(short.oi_expanding, Some(true));
    assert_eq!(short.oi_contracting, Some(false));
    assert_eq!(long.directional_cvd_imbalance, Some(0.2));
    assert_eq!(short.directional_cvd_imbalance, Some(-0.2));
    assert_eq!(short.oi_change_bps, Some(25.0));
    assert_eq!(short.directional_depth_imbalance, Some(0.35));
    assert_eq!(short.directional_liquidation_net_usdt, Some(900_000.0));
}

#[test]
fn unavailable_sources_produce_none_instead_of_false() {
    let mut record = minute(60_000);
    record.open_interest = None;
    record.open_interest_change = None;

    let factors = directional_factors(&record, MarketDirection::Short);

    assert_eq!(factors.oi_expanding, None);
    assert_eq!(factors.depth_aligned, None);
    assert_eq!(factors.liquidation_aligned, None);
}
