use super::*;
use crate::app::polymarket_probability::LatestQuoteV1;
use crate::config::{PolymarketAssetConfig, PolymarketContractKind, PolymarketSignalDirection};

fn sample(ts_ms: i64) -> ResearchSampleRef {
    ResearchSampleRef {
        source_kind: "microstructure".into(),
        sample_id: "sample-1".into(),
        sample_ts_ms: ts_ms,
        ..ResearchSampleRef::default()
    }
}

#[test]
fn polymarket_time_bucket_splits_five_minute_contract_by_remaining_time() {
    let cases = [
        (0, "Early5m"),
        (60_000, "Early5m"),
        (61_000, "Partial5m"),
        (210_000, "Partial5m"),
        (211_000, "Late5m"),
    ];
    for (sample_ts_ms, expected) in cases {
        let context = classify_contract_time(300, 300_000, sample_ts_ms);
        assert_eq!(context.time_bucket, expected);
    }
}

#[test]
fn polymarket_time_bucket_splits_ten_minute_and_reports_alpha_overlap() {
    let cases = [
        (0, "Direct10m", 1.0),
        (60_000, "Direct10m", 0.9),
        (61_000, "Partial10m", 539.0 / 600.0),
        (300_000, "Partial10m", 0.5),
        (301_000, "Late10m", 299.0 / 600.0),
    ];
    for (sample_ts_ms, expected, overlap) in cases {
        let context = classify_contract_time(600, 600_000, sample_ts_ms);
        assert_eq!(context.time_bucket, expected);
        assert!((context.horizon_overlap - overlap).abs() < 1e-9);
    }
}

fn snapshot(event_at_ms: i64) -> LatestQuoteSnapshotV1 {
    LatestQuoteSnapshotV1 {
        schema_version: "polymarket.latest.v2".into(),
        generated_at_ms: event_at_ms + 10,
        quotes: vec![LatestQuoteV1 {
            asset_id: "yes-token".into(),
            label: "BTC target YES".into(),
            market: "market-1".into(),
            event_at_ms,
            received_at_ms: event_at_ms + 10,
            best_bid: Some(0.31),
            best_ask: Some(0.33),
            mid_probability: Some(0.32),
            spread: Some(0.02),
            source: "websocket".into(),
        }],
    }
}

fn confirmed_long_alpha_sample() -> ResearchSampleRef {
    ResearchSampleRef {
        source_kind: "alpha".into(),
        sample_id: "alpha-long".into(),
        sample_ts_ms: 1_000,
        alpha_direction: "Long".into(),
        flow_state: "ValidContinuation".into(),
        cvd_trend: "Up".into(),
        depth_pressure: "BuyStrengthening".into(),
        vp_10m_position: "InsideValueArea".into(),
        research_direction: "Up".into(),
        execution_grade: true,
        ..ResearchSampleRef::default()
    }
}

#[test]
fn poly_probability_threshold_and_liquidity_confirmation_are_strict() {
    let classification = classify_poly_liquidity(
        &confirmed_long_alpha_sample(),
        Some(PolymarketSignalDirection::Long),
        Some(0.65),
        0.65,
        "Direct10m",
        "matched",
    );

    assert_eq!(classification.probability_state, "HighProbability");
    assert_eq!(classification.alpha_alignment, "SupportsAlpha");
    assert_eq!(classification.liquidity_state, "LiquidityConfirmed");
    assert_eq!(classification.combined_state, "PolyLiquidityConfirmed");

    let below = classify_poly_liquidity(
        &confirmed_long_alpha_sample(),
        Some(PolymarketSignalDirection::Long),
        Some(0.6499),
        0.65,
        "Direct10m",
        "matched",
    );
    assert_eq!(below.probability_state, "NeutralProbability");
    assert_eq!(below.combined_state, "LiquidityOnly");
}

#[test]
fn poly_direction_or_absorption_conflict_is_recorded_as_divergence() {
    let direction_conflict = classify_poly_liquidity(
        &confirmed_long_alpha_sample(),
        Some(PolymarketSignalDirection::Short),
        Some(0.8),
        0.65,
        "Direct10m",
        "matched",
    );
    assert_eq!(direction_conflict.alpha_alignment, "ConflictsAlpha");
    assert_eq!(direction_conflict.combined_state, "PolyLiquidityDivergence");

    let mut absorbed = confirmed_long_alpha_sample();
    absorbed.flow_state = "AbsorptionConfirmed".into();
    absorbed.depth_pressure = "SellStrengthening".into();
    let liquidity_conflict = classify_poly_liquidity(
        &absorbed,
        Some(PolymarketSignalDirection::Long),
        Some(0.8),
        0.65,
        "Direct10m",
        "matched",
    );
    assert_eq!(liquidity_conflict.liquidity_state, "LiquidityConflict");
    assert_eq!(liquidity_conflict.combined_state, "PolyLiquidityDivergence");
}

#[test]
fn late_poly_probability_never_confirms_alpha() {
    let classification = classify_poly_liquidity(
        &confirmed_long_alpha_sample(),
        Some(PolymarketSignalDirection::Long),
        Some(0.95),
        0.65,
        "Late10m",
        "matched",
    );

    assert_eq!(classification.probability_state, "HighProbability");
    assert_eq!(classification.combined_state, "LatePoly");
}

#[test]
fn fifteen_minute_contract_is_research_only_and_never_directly_confirms() {
    let context = classify_contract_time(900, 900_000, 0);
    assert_eq!(context.time_bucket, "Early15m");

    let classification = classify_poly_liquidity(
        &confirmed_long_alpha_sample(),
        Some(PolymarketSignalDirection::Long),
        Some(0.80),
        0.65,
        &context.time_bucket,
        "matched",
    );
    assert_eq!(classification.probability_state, "HighProbability");
    assert_eq!(classification.liquidity_state, "LiquidityConfirmed");
    assert_eq!(classification.combined_state, "PolyOnly");
}

#[test]
fn contract_time_prefers_configured_end_and_can_infer_aligned_boundary() {
    let configured = PolymarketAssetConfig {
        asset_id: "configured".into(),
        contract_horizon_secs: Some(300),
        contract_end_time_ms: Some(300_000),
        ..PolymarketAssetConfig::default()
    };
    let (configured_time, configured_source) = resolve_contract_time(&configured, 60_000);
    assert_eq!(configured_source, "Configured");
    assert_eq!(
        configured_time.expect("configured time").remaining_secs,
        240
    );

    let inferred = PolymarketAssetConfig {
        asset_id: "inferred".into(),
        contract_horizon_secs: Some(600),
        ..PolymarketAssetConfig::default()
    };
    let (inferred_time, inferred_source) = resolve_contract_time(&inferred, 61_000);
    assert_eq!(inferred_source, "UtcAlignedInferred");
    assert_eq!(inferred_time.expect("inferred time").remaining_secs, 539);
}

#[test]
fn probability_change_uses_only_quotes_at_or_before_each_horizon() {
    let mut quote_snapshot = snapshot(0);
    quote_snapshot.quotes[0].mid_probability = Some(0.30);
    for (event_at_ms, probability) in [(20_000, 0.35), (30_000, 0.40)] {
        let mut quote = quote_snapshot.quotes[0].clone();
        quote.event_at_ms = event_at_ms;
        quote.received_at_ms = event_at_ms + 5;
        quote.mid_probability = Some(probability);
        quote_snapshot.quotes.push(quote);
    }

    assert_eq!(
        probability_change_at_horizon(&quote_snapshot, "yes-token", 30_000, 10_000),
        Some(0.05)
    );
    assert_eq!(
        probability_change_at_horizon(&quote_snapshot, "yes-token", 30_000, 30_000),
        Some(0.10)
    );

    let mut sparse_snapshot = snapshot(0);
    sparse_snapshot.quotes[0].mid_probability = Some(0.30);
    for (event_at_ms, probability) in [(10_000, 0.35), (30_000, 0.40)] {
        let mut quote = sparse_snapshot.quotes[0].clone();
        quote.event_at_ms = event_at_ms;
        quote.mid_probability = Some(probability);
        sparse_snapshot.quotes.push(quote);
    }
    assert_eq!(
        probability_change_at_horizon(&sparse_snapshot, "yes-token", 30_000, 10_000),
        None
    );
}

#[test]
fn accepts_quote_at_exact_maximum_age() {
    let rows = join_rows(
        &sample(12_000),
        &["yes-token".into()],
        Some(&snapshot(10_000)),
        2_000,
    );

    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].join_status, "matched");
    assert_eq!(rows[0].quote_age_ms, Some(2_000));
    assert_eq!(rows[0].mid_probability, Some(0.32));
}

#[test]
fn rejects_stale_quote_and_blanks_probability_fields() {
    let rows = join_rows(
        &sample(12_001),
        &["yes-token".into()],
        Some(&snapshot(10_000)),
        2_000,
    );

    assert_eq!(rows[0].join_status, "stale_quote");
    assert_eq!(rows[0].quote_age_ms, Some(2_001));
    assert_eq!(rows[0].mid_probability, None);
    assert_eq!(rows[0].best_bid, None);
}

#[test]
fn rejects_quote_newer_than_sample() {
    let rows = join_rows(
        &sample(9_999),
        &["yes-token".into()],
        Some(&snapshot(10_000)),
        2_000,
    );

    assert_eq!(rows[0].join_status, "future_quote");
    assert_eq!(rows[0].quote_age_ms, Some(-1));
    assert_eq!(rows[0].mid_probability, None);
}

#[test]
fn chooses_nearest_earlier_quote_when_latest_arrival_is_in_the_future() {
    let mut quotes = snapshot(10_010);
    let mut earlier = quotes.quotes[0].clone();
    earlier.event_at_ms = 9_990;
    earlier.received_at_ms = 9_995;
    earlier.mid_probability = Some(0.31);
    quotes.quotes.insert(0, earlier);

    let rows = join_rows(&sample(10_000), &["yes-token".into()], Some(&quotes), 2_000);

    assert_eq!(rows[0].join_status, "matched");
    assert_eq!(rows[0].quote_event_at_ms, Some(9_990));
    assert_eq!(rows[0].quote_age_ms, Some(10));
    assert_eq!(rows[0].mid_probability, Some(0.31));
}

#[test]
fn emits_one_auditable_row_per_target_when_quote_is_missing() {
    let rows = join_rows(
        &sample(12_000),
        &["yes-token".into(), "no-token".into()],
        Some(&snapshot(11_000)),
        2_000,
    );

    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0].join_status, "matched");
    assert_eq!(rows[1].target_asset_id, "no-token");
    assert_eq!(rows[1].join_status, "no_quote");
    assert_eq!(rows[1].quote_event_at_ms, None);
}

#[test]
fn collector_writes_a_normalized_matched_context_row() {
    let root = std::env::temp_dir().join(format!(
        "polymarket-context-{}-{}",
        std::process::id(),
        chrono::Utc::now().timestamp_nanos_opt().unwrap_or_default()
    ));
    std::fs::create_dir_all(&root).expect("create test root");
    let latest_path = root.join("latest.json");
    let output_path = root.join("context.csv");
    std::fs::write(
        &latest_path,
        serde_json::to_vec(&snapshot(10_000)).expect("serialize snapshot"),
    )
    .expect("write snapshot");
    let mut config = Config::default();
    config.polymarket.assets = vec![PolymarketAssetConfig {
        asset_id: "yes-token".into(),
        label: "configured label".into(),
        supports_direction: Some(PolymarketSignalDirection::Long),
        contract_horizon_secs: Some(600),
        contract_end_time_ms: Some(612_000),
        ..PolymarketAssetConfig::default()
    }];
    config.polymarket.high_probability_threshold = 0.30;
    config.polymarket.latest_quotes_path = latest_path.to_string_lossy().into_owned();
    config.polymarket.research_context_csv_path = output_path.to_string_lossy().into_owned();
    config.slo.artifacts_dir = root.join("slo").to_string_lossy().into_owned();

    let mut alpha_sample = confirmed_long_alpha_sample();
    alpha_sample.sample_ts_ms = 12_000;
    PolymarketResearchContextCollector::new(&config).observe_samples(&[alpha_sample]);

    let csv = std::fs::read_to_string(&output_path).expect("context csv");
    assert!(csv.contains("polymarket.context.v2"));
    assert!(csv.contains("alpha-long"));
    assert!(csv.contains("yes-token"));
    assert!(csv.contains("BTC target YES"));
    assert!(csv.contains("contract_horizon_secs"));
    assert!(csv.contains("remaining_secs"));
    assert!(csv.contains("probability_state"));
    assert!(csv.contains("combined_state"));
    assert!(csv.contains("quote_source"));
    assert!(csv.contains("websocket"));
    assert!(csv.contains("Direct10m"));
    assert!(csv.contains("HighProbability"));
    assert!(csv.contains("SupportsAlpha"));
    assert!(csv.contains("PolyLiquidityConfirmed"));
    std::fs::remove_dir_all(root).expect("remove test root");
}

#[tokio::test]
async fn collector_schedules_rotation_on_background_storage_maintenance() {
    let root = std::env::temp_dir().join(format!(
        "polymarket-context-maintenance-{}-{}",
        std::process::id(),
        chrono::Utc::now().timestamp_nanos_opt().unwrap_or_default()
    ));
    std::fs::create_dir_all(&root).expect("create test root");
    let latest_path = root.join("latest.json");
    let output_path = root.join("context.csv");
    std::fs::write(
        &latest_path,
        serde_json::to_vec(&snapshot(10_000)).expect("serialize snapshot"),
    )
    .expect("write snapshot");
    let mut config = Config::default();
    config.polymarket.assets = vec![PolymarketAssetConfig {
        asset_id: "yes-token".into(),
        label: "configured label".into(),
        supports_direction: Some(PolymarketSignalDirection::Long),
        contract_horizon_secs: Some(600),
        contract_end_time_ms: Some(612_000),
        ..PolymarketAssetConfig::default()
    }];
    config.polymarket.latest_quotes_path = latest_path.to_string_lossy().into_owned();
    config.polymarket.research_context_csv_path = output_path.to_string_lossy().into_owned();
    config.storage.max_file_bytes = 1;
    config.storage.max_archives = 2;
    config.storage.research_budget_bytes = 10_000_000;
    config.slo.artifacts_dir = root.join("slo").to_string_lossy().into_owned();

    let (maintenance, worker) = crate::storage::StorageMaintenance::start(4);
    let collector = PolymarketResearchContextCollector::new_with_storage_maintenance(
        &config,
        Some(maintenance.clone()),
    );
    let mut alpha_sample = confirmed_long_alpha_sample();
    alpha_sample.sample_ts_ms = 12_000;
    collector.observe_samples(&[alpha_sample]);
    drop(collector);
    drop(maintenance);
    worker.await.expect("storage maintenance worker");

    assert!(root.join("context.csv.1.gz").exists());
    assert!(!root.join("context.csv.1").exists());
    std::fs::remove_dir_all(root).expect("remove test root");
}

#[test]
fn collector_uses_resolved_registry_and_only_active_contract_at_sample_time() {
    let root = std::env::temp_dir().join(format!(
        "polymarket-dynamic-context-{}-{}",
        std::process::id(),
        chrono::Utc::now().timestamp_nanos_opt().unwrap_or_default()
    ));
    std::fs::create_dir_all(&root).expect("create test root");
    let latest_path = root.join("latest.json");
    let resolved_path = root.join("resolved.json");
    let output_path = root.join("context.csv");
    let mut current_snapshot = snapshot(12_000);
    current_snapshot.quotes[0].asset_id = "active-token".into();
    std::fs::write(
        &latest_path,
        serde_json::to_vec(&current_snapshot).expect("serialize snapshot"),
    )
    .expect("write snapshot");
    std::fs::write(
        &resolved_path,
        serde_json::to_vec(&serde_json::json!({
            "schema_version": "polymarket.assets.v1",
            "generated_at_ms": 12_000,
            "assets": [
                {
                    "asset_id": "active-token",
                    "label": "BTC-up-15m-current",
                    "supports_direction": "Long",
                    "contract_horizon_secs": 900,
                    "contract_start_time_ms": 0,
                    "contract_end_time_ms": 900_000
                },
                {
                    "asset_id": "next-token",
                    "label": "BTC-up-15m-next",
                    "supports_direction": "Long",
                    "contract_horizon_secs": 900,
                    "contract_start_time_ms": 900_000,
                    "contract_end_time_ms": 1_800_000
                }
            ]
        }))
        .expect("serialize resolved assets"),
    )
    .expect("write resolved assets");

    let mut config = Config::default();
    config.polymarket.auto_markets = vec![crate::config::PolymarketAutoMarketConfig {
        event_slug_prefix: "btc-updown-15m".into(),
        contract_horizon_secs: 900,
    }];
    config.polymarket.latest_quotes_path = latest_path.to_string_lossy().into_owned();
    config.polymarket.resolved_assets_path = resolved_path.to_string_lossy().into_owned();
    config.polymarket.research_context_csv_path = output_path.to_string_lossy().into_owned();
    config.slo.artifacts_dir = root.join("slo").to_string_lossy().into_owned();

    let mut alpha_sample = confirmed_long_alpha_sample();
    alpha_sample.sample_ts_ms = 12_000;
    PolymarketResearchContextCollector::new(&config).observe_samples(&[alpha_sample]);

    let csv = std::fs::read_to_string(&output_path).expect("context csv");
    assert!(csv.contains("active-token"));
    assert!(csv.contains("Early15m"));
    assert!(!csv.contains("next-token"));
    std::fs::remove_dir_all(root).expect("remove test root");
}

#[test]
fn terminal_status_ranks_fresh_closed_probabilities_for_active_contract() {
    let root = std::env::temp_dir().join(format!(
        "polymarket-terminal-status-{}-{}",
        std::process::id(),
        chrono::Utc::now().timestamp_nanos_opt().unwrap_or_default()
    ));
    std::fs::create_dir_all(&root).expect("create test root");
    let latest_path = root.join("latest.json");
    let resolved_path = root.join("resolved.json");
    let assets = vec![
        PolymarketAssetConfig {
            asset_id: "up-token".into(),
            label: "BTC-up-5m-current".into(),
            supports_direction: Some(PolymarketSignalDirection::Long),
            contract_horizon_secs: Some(300),
            contract_start_time_ms: Some(0),
            contract_end_time_ms: Some(300_000),
            ..PolymarketAssetConfig::default()
        },
        PolymarketAssetConfig {
            asset_id: "down-token".into(),
            label: "BTC-down-5m-current".into(),
            supports_direction: Some(PolymarketSignalDirection::Short),
            contract_horizon_secs: Some(300),
            contract_start_time_ms: Some(0),
            contract_end_time_ms: Some(300_000),
            ..PolymarketAssetConfig::default()
        },
    ];
    std::fs::write(
        &resolved_path,
        serde_json::to_vec(&ResolvedAssetsSnapshotV1 {
            schema_version: "polymarket.assets.v1".into(),
            generated_at_ms: 12_000,
            assets,
        })
        .expect("serialize resolved assets"),
    )
    .expect("write resolved assets");
    std::fs::write(
        &latest_path,
        serde_json::to_vec(&LatestQuoteSnapshotV1 {
            schema_version: "polymarket.latest.v2".into(),
            generated_at_ms: 11_510,
            quotes: vec![
                LatestQuoteV1 {
                    asset_id: "up-token".into(),
                    label: "BTC-up-5m-current".into(),
                    market: "btc-5m".into(),
                    event_at_ms: 11_500,
                    received_at_ms: 11_510,
                    best_bid: Some(0.63),
                    best_ask: Some(0.64),
                    mid_probability: Some(0.635),
                    spread: Some(0.01),
                    source: "websocket".into(),
                },
                LatestQuoteV1 {
                    asset_id: "down-token".into(),
                    label: "BTC-down-5m-current".into(),
                    market: "btc-5m".into(),
                    event_at_ms: 11_500,
                    received_at_ms: 11_510,
                    best_bid: Some(0.36),
                    best_ask: Some(0.37),
                    mid_probability: Some(0.365),
                    spread: Some(0.01),
                    source: "websocket".into(),
                },
            ],
        })
        .expect("serialize latest quotes"),
    )
    .expect("write latest quotes");

    let mut config = Config::default();
    config.polymarket.auto_markets = vec![crate::config::PolymarketAutoMarketConfig {
        event_slug_prefix: "btc-updown-5m".into(),
        contract_horizon_secs: 300,
    }];
    config.polymarket.resolved_assets_path = resolved_path.to_string_lossy().into_owned();
    config.polymarket.latest_quotes_path = latest_path.to_string_lossy().into_owned();
    config.polymarket.research_context_csv_path =
        root.join("context.csv").to_string_lossy().into_owned();

    let status = PolymarketResearchContextCollector::new(&config)
        .format_terminal_status_cn(12_000)
        .expect("enabled Poly status");

    assert_eq!(status, "[Poly] 5m Up 63.5% > Down 36.5% (4m48s)");
    std::fs::remove_dir_all(root).expect("remove test root");
}

#[test]
fn terminal_status_does_not_render_target_contract_lifetimes_as_directional_horizons() {
    let mut config = Config::default();
    config.polymarket.assets = vec![
        PolymarketAssetConfig {
            asset_id: "up-token".into(),
            contract_kind: PolymarketContractKind::Directional,
            supports_direction: Some(PolymarketSignalDirection::Long),
            contract_horizon_secs: Some(300),
            contract_start_time_ms: Some(0),
            contract_end_time_ms: Some(300_000),
            ..PolymarketAssetConfig::default()
        },
        PolymarketAssetConfig {
            asset_id: "down-token".into(),
            contract_kind: PolymarketContractKind::Directional,
            supports_direction: Some(PolymarketSignalDirection::Short),
            contract_horizon_secs: Some(300),
            contract_start_time_ms: Some(0),
            contract_end_time_ms: Some(300_000),
            ..PolymarketAssetConfig::default()
        },
        PolymarketAssetConfig {
            asset_id: "target-yes".into(),
            contract_kind: PolymarketContractKind::TerminalAbove,
            outcome_label: "Yes".into(),
            target_price: Some(64_000.0),
            contract_horizon_secs: Some(604_772),
            contract_start_time_ms: Some(0),
            contract_end_time_ms: Some(604_772_000),
            ..PolymarketAssetConfig::default()
        },
    ];
    config.polymarket.latest_quotes_path = std::env::temp_dir()
        .join("missing-target-horizon-quotes.json")
        .to_string_lossy()
        .into_owned();

    let status = PolymarketResearchContextCollector::new(&config)
        .format_terminal_status_cn(12_000)
        .expect("Poly status");

    assert!(status.contains("5m 等待报价:双边缺失"));
    assert!(!status.contains("604772s"));
}

#[test]
fn terminal_status_marks_two_sided_quotes_stale_after_age_limit() {
    let root = std::env::temp_dir().join(format!(
        "polymarket-terminal-stale-{}-{}",
        std::process::id(),
        chrono::Utc::now().timestamp_nanos_opt().unwrap_or_default()
    ));
    std::fs::create_dir_all(&root).expect("create test root");
    let latest_path = root.join("latest.json");
    std::fs::write(
        &latest_path,
        serde_json::to_vec(&LatestQuoteSnapshotV1 {
            schema_version: "polymarket.latest.v2".into(),
            generated_at_ms: 9_010,
            quotes: vec![
                LatestQuoteV1 {
                    asset_id: "up-token".into(),
                    label: "up".into(),
                    market: "btc-5m".into(),
                    event_at_ms: 9_000,
                    received_at_ms: 9_010,
                    best_bid: Some(0.60),
                    best_ask: Some(0.61),
                    mid_probability: Some(0.605),
                    spread: Some(0.01),
                    source: "websocket".into(),
                },
                LatestQuoteV1 {
                    asset_id: "down-token".into(),
                    label: "down".into(),
                    market: "btc-5m".into(),
                    event_at_ms: 9_000,
                    received_at_ms: 9_010,
                    best_bid: Some(0.39),
                    best_ask: Some(0.40),
                    mid_probability: Some(0.395),
                    spread: Some(0.01),
                    source: "websocket".into(),
                },
            ],
        })
        .expect("serialize latest quotes"),
    )
    .expect("write latest quotes");
    let mut config = Config::default();
    config.polymarket.assets = vec![
        PolymarketAssetConfig {
            asset_id: "up-token".into(),
            supports_direction: Some(PolymarketSignalDirection::Long),
            contract_horizon_secs: Some(300),
            contract_start_time_ms: Some(0),
            contract_end_time_ms: Some(300_000),
            ..PolymarketAssetConfig::default()
        },
        PolymarketAssetConfig {
            asset_id: "down-token".into(),
            supports_direction: Some(PolymarketSignalDirection::Short),
            contract_horizon_secs: Some(300),
            contract_start_time_ms: Some(0),
            contract_end_time_ms: Some(300_000),
            ..PolymarketAssetConfig::default()
        },
    ];
    config.polymarket.latest_quotes_path = latest_path.to_string_lossy().into_owned();

    let status = PolymarketResearchContextCollector::new(&config)
        .format_terminal_status_cn(12_000)
        .expect("enabled Poly status");

    assert!(status.contains("5m 报价陈旧"));
    assert!(status.contains("age=3.0s"));
    std::fs::remove_dir_all(root).expect("remove test root");
}

#[test]
fn terminal_status_does_not_reuse_probability_when_current_quote_is_missing() {
    let root = std::env::temp_dir().join(format!(
        "polymarket-terminal-waiting-{}-{}",
        std::process::id(),
        chrono::Utc::now().timestamp_nanos_opt().unwrap_or_default()
    ));
    std::fs::create_dir_all(&root).expect("create test root");
    let mut config = Config::default();
    config.polymarket.assets = vec![
        PolymarketAssetConfig {
            asset_id: "up-token".into(),
            supports_direction: Some(PolymarketSignalDirection::Long),
            contract_horizon_secs: Some(300),
            contract_start_time_ms: Some(0),
            contract_end_time_ms: Some(300_000),
            ..PolymarketAssetConfig::default()
        },
        PolymarketAssetConfig {
            asset_id: "down-token".into(),
            supports_direction: Some(PolymarketSignalDirection::Short),
            contract_horizon_secs: Some(300),
            contract_start_time_ms: Some(0),
            contract_end_time_ms: Some(300_000),
            ..PolymarketAssetConfig::default()
        },
    ];
    config.polymarket.latest_quotes_path = root.join("missing.json").to_string_lossy().into();

    let status = PolymarketResearchContextCollector::new(&config)
        .format_terminal_status_cn(12_000)
        .expect("enabled Poly status");

    assert_eq!(status, "[Poly] 5m 等待报价:双边缺失 (4m48s)");
    std::fs::remove_dir_all(root).expect("remove test root");
}

#[test]
fn terminal_probability_ranking_rejects_non_closing_binary_market() {
    let ranking =
        classify_terminal_probability_ranking(Some((0.70, 100)), Some((0.40, 100)), 2_000);

    assert_eq!(ranking.state, "实时");
    assert_eq!(ranking.constraint, "概率不闭合");
    assert_eq!(ranking.most_likely, None);
    assert_eq!(ranking.least_likely, None);
}

#[test]
fn terminal_probability_ranking_does_not_break_an_indistinguishable_tie() {
    let ranking =
        classify_terminal_probability_ranking(Some((0.5004, 100)), Some((0.4996, 100)), 2_000);

    assert_eq!(ranking.state, "实时");
    assert_eq!(ranking.constraint, "概率持平");
    assert_eq!(ranking.most_likely, None);
    assert_eq!(ranking.least_likely, None);
}

#[test]
fn terminal_contract_pair_rejects_up_down_from_different_contract_clocks() {
    let assets = vec![
        PolymarketAssetConfig {
            asset_id: "up-current".into(),
            supports_direction: Some(PolymarketSignalDirection::Long),
            contract_horizon_secs: Some(300),
            contract_start_time_ms: Some(0),
            contract_end_time_ms: Some(300_000),
            ..PolymarketAssetConfig::default()
        },
        PolymarketAssetConfig {
            asset_id: "down-wrong-clock".into(),
            supports_direction: Some(PolymarketSignalDirection::Short),
            contract_horizon_secs: Some(300),
            contract_start_time_ms: Some(0),
            contract_end_time_ms: Some(600_000),
            ..PolymarketAssetConfig::default()
        },
    ];
    let active = assets.iter().collect::<Vec<_>>();

    let pair = select_terminal_contract_pair(&active);

    assert!(pair.is_none());
}

#[test]
fn terminal_status_reports_stopped_collector_when_registry_is_exhausted() {
    let root = std::env::temp_dir().join(format!(
        "polymarket-terminal-stopped-{}-{}",
        std::process::id(),
        chrono::Utc::now().timestamp_nanos_opt().unwrap_or_default()
    ));
    std::fs::create_dir_all(&root).expect("create test root");
    let resolved_path = root.join("resolved.json");
    std::fs::write(
        &resolved_path,
        serde_json::to_vec(&ResolvedAssetsSnapshotV1 {
            schema_version: "polymarket.assets.v1".into(),
            generated_at_ms: 0,
            assets: vec![PolymarketAssetConfig {
                asset_id: "expired-up".into(),
                supports_direction: Some(PolymarketSignalDirection::Long),
                contract_horizon_secs: Some(300),
                contract_start_time_ms: Some(0),
                contract_end_time_ms: Some(300_000),
                ..PolymarketAssetConfig::default()
            }],
        })
        .expect("serialize exhausted registry"),
    )
    .expect("write exhausted registry");
    let mut config = Config::default();
    config.polymarket.auto_markets = vec![crate::config::PolymarketAutoMarketConfig {
        event_slug_prefix: "btc-updown-5m".into(),
        contract_horizon_secs: 300,
    }];
    config.polymarket.resolved_assets_path = resolved_path.to_string_lossy().into_owned();
    config.polymarket.latest_quotes_path = root.join("missing.json").to_string_lossy().into();
    config.polymarket.research_context_csv_path =
        root.join("context.csv").to_string_lossy().into_owned();

    let status = PolymarketResearchContextCollector::new(&config)
        .format_terminal_status_cn(361_000)
        .expect("enabled Poly status");

    assert!(status.contains("状态=采集器停更"));
    assert!(status.contains("自动换期=失败"));
    assert!(!status.contains("状态=等待换期"));
    std::fs::remove_dir_all(root).expect("remove test root");
}
