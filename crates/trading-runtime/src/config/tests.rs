use super::{
    AlphaRuleStage, Config, MicrostructureFreezeConfig, MicrostructureSampleConfig,
    PolyTwoLegResearchConfig, PolymarketAssetConfig, PolymarketSignalDirection, SettlementLane,
    TenMinuteCandidateMiningConfig, TenMinuteM0ProbabilityConfig, TenMinutePricingResearchConfig,
    WallV2Config,
};

const SAMPLE_CONFIG_PATH: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../config.yaml");

#[test]
fn production_config_routes_every_settlement_lane_through_kernel() {
    let config = Config::load(SAMPLE_CONFIG_PATH).expect("config.yaml should load");

    assert_eq!(
        serde_yaml::to_value(&config.settlement.lanes).unwrap(),
        serde_yaml::to_value(&Config::default().settlement.lanes).unwrap()
    );
}

#[test]
fn settlement_lane_round_trips_all_variants() {
    for lane in SettlementLane::ALL {
        assert_eq!(SettlementLane::parse(lane.as_str()).unwrap(), lane);
    }
    assert!(SettlementLane::ALL.contains(&SettlementLane::CrowdEntryForecast));
}

#[test]
fn default_config_passes_semantic_validation() {
    Config::default()
        .validate()
        .expect("default config is valid");
}

#[test]
fn wall_v2_defaults_match_the_approved_deterministic_protocol() {
    let wall = WallV2Config::default();
    assert_eq!(
        wall.cumulative_notional_shares,
        vec![0.05, 0.15, 0.30, 0.50, 0.70, 0.85, 0.95, 1.0]
    );
    assert_eq!(wall.gap_median_multiplier, 3.0);
    assert_eq!(wall.gap_quantile, 0.95);
    assert_eq!(wall.cluster_gap_quantile, 0.75);
    assert_eq!(wall.local_peer_levels, 50);
    assert_eq!(wall.minimum_peer_levels, 20);
    assert_eq!(wall.vacuum_density_recovery_ratio, 0.60);
    assert_eq!(wall.vacuum_max_density_ratio, 0.50);
    assert_eq!(wall.vacuum_min_span_local_medians, 6.0);
    assert_eq!(wall.vacuum_min_persistent_snapshots, 3);
    assert_eq!(wall.minimum_local_median_multiple, 4.0);
    assert_eq!(wall.minimum_side_notional_share, 0.01);
    assert_eq!(wall.minimum_notional_usdt, 100_000.0);
    assert_eq!(wall.minimum_candidate_updates, 3);
    assert_eq!(wall.maximum_candidate_distance_bps, 50.0);
    assert_eq!(wall.attribution_wait_ms, 250);
    assert_eq!(wall.source_freshness_ms, 1_000);
    assert_eq!(wall.freshness_state_retention_ms, 3_000);
    assert_eq!(wall.warmup_secs, 30);
    assert_eq!(wall.topology_interval_ms, 1_000);
    assert_eq!(wall.minimum_free_disk_gib, 15);
}

#[test]
fn wall_v2_validation_rejects_non_monotonic_boundaries_and_unsafe_thresholds() {
    let mut config = Config::default();
    config.wall_v2.cumulative_notional_shares = vec![0.05, 0.5, 0.3, 1.0];
    assert!(
        config
            .validate()
            .unwrap_err()
            .to_string()
            .contains("cumulative_notional_shares")
    );

    let mut config = Config::default();
    config.wall_v2.vacuum_density_recovery_ratio = 0.0;
    assert!(
        config
            .validate()
            .unwrap_err()
            .to_string()
            .contains("vacuum_density_recovery_ratio")
    );

    let mut config = Config::default();
    config.wall_v2.vacuum_min_persistent_snapshots = 0;
    assert!(
        config
            .validate()
            .unwrap_err()
            .to_string()
            .contains("vacuum_min_persistent_snapshots")
    );

    let mut config = Config::default();
    config.wall_v2.spoof_withdrawal_ratio = 0.0;
    assert!(
        config
            .validate()
            .unwrap_err()
            .to_string()
            .contains("spoof_withdrawal_ratio")
    );

    let mut config = Config::default();
    config.wall_v2.attribution_wait_ms = 0;
    assert!(
        config
            .validate()
            .unwrap_err()
            .to_string()
            .contains("attribution_wait_ms")
    );

    let mut config = Config::default();
    config.wall_v2.freshness_state_retention_ms = 999;
    assert!(
        config
            .validate()
            .unwrap_err()
            .to_string()
            .contains("freshness_state_retention_ms")
    );
}

#[test]
fn sample_config_enables_v2_research_collection_without_enabling_trading() {
    let config = Config::load(SAMPLE_CONFIG_PATH).expect("config.yaml should load");
    assert!(config.wall_v2.enabled);
    assert!(config.dry_run);
    assert_eq!(config.wall_v2.minimum_free_disk_gib, 15);
    assert!(config.market_tape.enabled);
    assert_eq!(config.market_tape.fair_read_batch, 64);
    assert_eq!(config.market_tape.enabled_feeds.len(), 5);
}

#[test]
fn settlement_configuration_is_kernel_only() {
    let encoded = serde_yaml::to_string(&Config::default().settlement.lanes).unwrap();
    for lane in SettlementLane::ALL {
        assert!(
            encoded.contains(&format!("{}: kernel", lane.as_str())),
            "{} must remain in the compatibility schema",
            lane.as_str()
        );
    }

    for unsupported in ["legacy", "shadow"] {
        let yaml = format!("ten_minute_pricing: {unsupported}\n");
        let error = serde_yaml::from_str::<super::SettlementLaneModes>(&yaml)
            .expect_err("non-kernel lane must fail while loading");
        assert!(
            error
                .to_string()
                .contains("settlement.lanes.ten_minute_pricing")
        );
        assert!(error.to_string().contains("kernel"));
    }
}

#[test]
fn sample_config_routes_binance_through_local_proxy() {
    let config = Config::load(SAMPLE_CONFIG_PATH).expect("config.yaml should load");
    assert_eq!(
        config.liquidity.binance_proxy_url.as_deref(),
        Some("http://127.0.0.1:7897")
    );
}

#[test]
fn sample_config_routes_polymarket_through_local_proxy() {
    let config = Config::load(SAMPLE_CONFIG_PATH).expect("config.yaml should load");
    assert_eq!(
        config.polymarket.proxy_url.as_deref(),
        Some("http://127.0.0.1:7897")
    );
}

#[test]
fn semantic_validation_rejects_alpha_stage_overlap() {
    let mut config = Config::default();
    config.alpha.live = vec!["R2S-HQ".into()];
    config.alpha.paper = vec!["R2S-HQ".into()];

    let error = config
        .validate()
        .expect_err("stage overlap must fail closed");
    assert!(error.to_string().contains("multiple Alpha stages"));
}

#[test]
fn semantic_validation_rejects_invalid_settlement_maintenance() {
    let mut config = Config::default();
    config.settlement.retention_days = 0;
    config.settlement.maintenance_interval_secs = 0;

    let error = config
        .validate()
        .expect_err("zero settlement maintenance values must fail closed");
    assert!(error.to_string().contains("retention_days"));
}

#[test]
fn semantic_validation_rejects_zero_settlement_cleanup_batch() {
    let mut config = Config::default();
    config.settlement.cleanup_batch_size = 0;

    let error = config
        .validate()
        .expect_err("zero settlement cleanup batch must fail closed");
    assert!(error.to_string().contains("cleanup_batch_size"));
}

#[test]
fn semantic_validation_rejects_zero_compact_depth_retention() {
    let mut config = Config::default();
    config.microstructure_samples.depth_compact_retention_days = 0;

    let error = config
        .validate()
        .expect_err("zero compact-depth retention must fail closed");
    assert!(error.to_string().contains("depth_compact_retention_days"));
}

#[test]
fn compact_depth_archive_overrides_are_independent_from_raw_tape_rotation() {
    let config: MicrostructureSampleConfig = serde_yaml::from_str(
        r#"
depth_compact_archive_enabled: false
depth_compact_archive_root: custom/compact-depth
depth_compact_retention_days: 14
depth_delta_tape_max_bytes: 123456
depth_delta_tape_max_archives: 9
"#,
    )
    .expect("compact depth overrides should deserialize");

    assert!(!config.depth_compact_archive_enabled);
    assert_eq!(config.depth_compact_archive_root, "custom/compact-depth");
    assert_eq!(config.depth_compact_retention_days, 14);
    assert_eq!(config.depth_delta_tape_max_bytes, 123_456);
    assert_eq!(config.depth_delta_tape_max_archives, 9);
}

#[test]
fn default_scan_minutes_include_three_minute_checkpoint() {
    assert_eq!(Config::default().scan_minutes, vec![0, 3, 5, 8]);
}

#[test]
fn crowd_entry_defaults_are_research_only_and_isolated() {
    let config = Config::default();
    assert_eq!(
        config.crowd_entry_forecast.joint_path_mode,
        crate::config::CrowdEntryJointPathMode::Shadow
    );
    assert_eq!(
        config.crowd_entry_forecast.joint_path_artifact_path,
        "artifacts/crowd_entry/joint_path_v6.json"
    );
    assert_eq!(config.crowd_entry_forecast.max_snapshot_age_ms, 2_000);
    assert_eq!(config.crowd_entry_forecast.monte_carlo_paths, 20_000);
    assert_eq!(config.crowd_entry_forecast.monte_carlo_batches, 20);
    assert_eq!(config.crowd_entry_forecast.monte_carlo_step_secs, 5);
    assert_eq!(
        config.crowd_entry_forecast.monte_carlo_min_recent_trades,
        20
    );
    assert!((config.crowd_entry_forecast.monte_carlo_advice_threshold - 0.57).abs() < 1e-12);
    assert!(!config.crowd_entry_forecast.allow_paper);
    assert!(!config.crowd_entry_forecast.allow_live);
}

#[test]
fn ten_minute_candidate_mining_defaults_to_research_only() {
    let default_config = Config::default();
    assert!(default_config.ten_minute_candidate_mining.enabled);
    assert_eq!(
        default_config
            .ten_minute_candidate_mining
            .calibration_min_events,
        600
    );
    assert_eq!(
        default_config
            .ten_minute_candidate_mining
            .calibration_min_span_hours,
        120
    );
    assert_eq!(
        default_config
            .ten_minute_candidate_mining
            .calibration_min_events_per_session,
        120
    );
    assert_eq!(
        default_config
            .ten_minute_candidate_mining
            .max_interaction_order,
        2
    );
    assert_eq!(
        default_config
            .ten_minute_candidate_mining
            .max_candidates_per_window,
        50_000
    );
    assert_eq!(
        default_config
            .ten_minute_candidate_mining
            .min_window_sample_coverage_ratio,
        1.0
    );
    assert!(
        default_config
            .ten_minute_candidate_mining
            .state_path
            .ends_with("_v6.json")
    );
    assert_eq!(
        default_config.ten_minute_candidate_mining.fair_model_path,
        "logs/ten_minute_fair_model_v3.json"
    );
    assert_eq!(
        default_config
            .ten_minute_candidate_mining
            .model_validation_min_events,
        144
    );
    assert_eq!(
        default_config
            .ten_minute_candidate_mining
            .model_validation_max_ece,
        0.04
    );
    assert_eq!(
        default_config
            .ten_minute_candidate_mining
            .model_validation_min_actionable_events,
        36
    );
    assert_eq!(
        default_config
            .ten_minute_candidate_mining
            .drift_window_count,
        3
    );
    assert_eq!(
        default_config.ten_minute_candidate_mining.drift_watch_psi,
        0.10
    );
    assert_eq!(
        default_config.ten_minute_candidate_mining.drift_block_psi,
        0.25
    );
    assert!(
        !default_config
            .ten_minute_candidate_mining
            .auto_register_paper
    );
    assert!(
        !default_config
            .ten_minute_candidate_mining
            .auto_register_live
    );

    let sample = Config::load(SAMPLE_CONFIG_PATH).expect("config.yaml should load");
    assert!(sample.ten_minute_candidate_mining.enabled);
    assert_eq!(
        sample.ten_minute_candidate_mining.calibration_min_events,
        600
    );
    assert_eq!(
        sample
            .ten_minute_candidate_mining
            .calibration_min_span_hours,
        120
    );
    assert_eq!(
        sample
            .ten_minute_candidate_mining
            .calibration_min_events_per_session,
        120
    );
    assert_eq!(
        sample
            .ten_minute_candidate_mining
            .model_validation_min_events,
        144
    );
    assert_eq!(
        sample
            .ten_minute_candidate_mining
            .model_validation_min_actionable_events,
        36
    );
    assert!(!sample.ten_minute_candidate_mining.auto_register_live);
}

#[test]
fn ten_minute_m0_probability_defaults_to_research_only_and_isolated() {
    for config in [
        Config::default(),
        Config::load(SAMPLE_CONFIG_PATH).expect("config.yaml should load"),
    ] {
        let m0 = &config.ten_minute_m0_probability;
        assert!(m0.enabled);
        assert_eq!(m0.sample_minute, 0);
        assert_eq!(
            m0.internal_model_path,
            "logs/ten_minute_m0_internal_model_v1.json"
        );
        assert_eq!(
            m0.poly_model_path,
            "logs/ten_minute_m0_poly_challenger_v1.json"
        );
        assert_eq!(
            m0.validation_state_path,
            "logs/ten_minute_m0_validation_v1.json"
        );
        assert_eq!(m0.predictions_path, "logs/ten_minute_m0_predictions_v1.csv");
        assert_eq!(m0.runtime_state_path, "logs/ten_minute_m0_runtime_v1.json");
        assert_eq!(m0.poly_quote_max_age_ms, 2_000);
        assert_eq!(m0.min_future_events, 240);
        assert_eq!(m0.min_future_span_hours, 48);
        assert_eq!(m0.min_events_per_session, 50);
        assert_eq!(m0.min_events_per_volatility_bucket, 50);
        assert_eq!(m0.min_high_confidence_events, 50);
        assert_eq!(m0.max_ece, 0.04);
        assert!(!m0.allow_paper);
        assert!(!m0.allow_live);
        assert!(!m0.auto_register);
    }
}

#[test]
fn research_runtime_fields_remain_yaml_overridable() {
    let pricing: TenMinutePricingResearchConfig =
        serde_yaml::from_str("enabled: false\nsample_minutes: [1, 6]\nmax_markout_lag_ms: 7777\n")
            .expect("pricing overrides should deserialize");
    assert!(!pricing.enabled);
    assert_eq!(pricing.sample_minutes, vec![1, 6]);
    assert_eq!(pricing.max_markout_lag_ms, 7_777);
    assert_eq!(pricing.sample_capture_max_delay_ms, 10_000);

    let m0: TenMinuteM0ProbabilityConfig = serde_yaml::from_str(
        "poly_quote_max_age_ms: 3210\nmin_future_events: 999\nmax_ece: 0.025\n",
    )
    .expect("M0 overrides should deserialize");
    assert_eq!(m0.poly_quote_max_age_ms, 3_210);
    assert_eq!(m0.min_future_events, 999);
    assert_eq!(m0.max_ece, 0.025);
    assert_eq!(m0.min_future_span_hours, 48);

    let two_leg: PolyTwoLegResearchConfig =
        serde_yaml::from_str("sample_minutes: [2, 7]\nquote_max_age_ms: 4321\nmax_spread: 0.07\n")
            .expect("two-leg overrides should deserialize");
    assert_eq!(two_leg.sample_minutes, vec![2, 7]);
    assert_eq!(two_leg.quote_max_age_ms, 4_321);
    assert_eq!(two_leg.max_spread, 0.07);
    assert_eq!(two_leg.phase_capture_delay_ms, 5_000);

    let mining: TenMinuteCandidateMiningConfig = serde_yaml::from_str(
        "calibration_min_events: 777\nmax_fdr_q: 0.03\nmax_active_candidates: 9\n",
    )
    .expect("candidate-mining overrides should deserialize");
    assert_eq!(mining.calibration_min_events, 777);
    assert_eq!(mining.max_fdr_q, 0.03);
    assert_eq!(mining.max_active_candidates, 9);
    assert_eq!(mining.calibration_min_span_hours, 120);

    let freeze: MicrostructureFreezeConfig = serde_yaml::from_str(
        "enabled: true\nmax_active_candidates: 8\nstate_path: custom/freeze.json\n",
    )
    .expect("microstructure-freeze overrides should deserialize");
    assert!(freeze.enabled);
    assert_eq!(freeze.max_active_candidates, 8);
    assert_eq!(freeze.state_path, "custom/freeze.json");
    assert_eq!(freeze.max_active_contexts_per_family, 2);
}

#[test]
fn ten_minute_m0_probability_semantic_validation_fails_closed() {
    let mut config = Config::default();
    config.ten_minute_m0_probability.sample_minute = 3;
    let error = config
        .validate()
        .expect_err("non-M0 sample minute must fail closed");
    assert!(error.to_string().contains("sample_minute"));

    let mut config = Config::default();
    config.ten_minute_m0_probability.max_ece = f64::NAN;
    let error = config
        .validate()
        .expect_err("non-finite ECE must fail closed");
    assert!(error.to_string().contains("max_ece"));

    let mut config = Config::default();
    config.ten_minute_m0_probability.allow_live = true;
    let error = config
        .validate()
        .expect_err("M0 probability must remain research-only");
    assert!(error.to_string().contains("research-only"));
}

#[test]
fn ten_minute_m0_protocol_hash_binds_behavior_not_storage_location() {
    let base = Config::default().ten_minute_m0_probability;
    let base_hash = base.protocol_hash();

    let mut changed_gate = base.clone();
    changed_gate.max_ece = 0.05;
    assert_ne!(base_hash, changed_gate.protocol_hash());

    let mut relocated = base;
    relocated.internal_model_path = "elsewhere/internal.json".to_string();
    relocated.runtime_state_path = "elsewhere/runtime.json".to_string();
    assert_eq!(base_hash, relocated.protocol_hash());
}

#[test]
fn cross_market_probability_defaults_to_research_guidance_only() {
    let default_config = Config::default();
    assert!(default_config.cross_market_probability.enabled);
    assert_eq!(
        default_config
            .cross_market_probability
            .min_fair_independent_samples,
        80
    );
    assert_eq!(
        default_config
            .cross_market_probability
            .min_consensus_independent_samples,
        80
    );
    assert_eq!(
        default_config.cross_market_probability.signals_csv_path,
        "logs/cross_market_probability_signals_v4.csv"
    );
    assert_eq!(
        default_config.cross_market_probability.pending_path,
        "logs/cross_market_probability_pending_v1.json"
    );
    assert!(
        !default_config
            .cross_market_probability
            .seed_fair_from_alpha_history
    );
    assert!(!default_config.cross_market_probability.live_enabled);

    let sample = Config::load(SAMPLE_CONFIG_PATH).expect("config.yaml should load");
    assert!(sample.cross_market_probability.enabled);
    assert!(!sample.cross_market_probability.live_enabled);
}

#[test]
fn polymarket_probability_collector_is_public_and_opt_in_by_default() {
    let default_config = Config::default();
    assert!(default_config.polymarket.assets.is_empty());
    assert_eq!(
        default_config.polymarket.websocket_url,
        "wss://ws-subscriptions-clob.polymarket.com/ws/market"
    );
    assert_eq!(
        default_config.polymarket.output_csv_path,
        "logs/polymarket_probability_tape_v1.csv"
    );
    assert!(!default_config.polymarket.record_depth_levels);
    assert_eq!(
        default_config.polymarket.latest_quotes_path,
        "logs/polymarket_latest_quotes_v2.json"
    );
    assert_eq!(
        default_config.polymarket.research_context_csv_path,
        "logs/polymarket_research_context_v2.csv"
    );
    assert_eq!(default_config.polymarket.max_research_quote_age_ms, 2_000);
    assert_eq!(
        default_config.polymarket.clob_api_url,
        "https://clob.polymarket.com"
    );
    assert_eq!(default_config.polymarket.rest_midpoint_interval_ms, 1_000);
    assert_eq!(default_config.polymarket.rest_timeout_ms, 3_000);
    assert_eq!(default_config.polymarket.rest_batch_initial_size, 8);
    assert_eq!(default_config.polymarket.rest_batch_min_size, 4);
    assert_eq!(default_config.polymarket.rest_batch_max_size, 12);
    assert_eq!(default_config.polymarket.rest_max_concurrency, 2);
    assert_eq!(default_config.polymarket.rest_next_interval_ms, 3_000);
    assert_eq!(default_config.polymarket.rest_target_interval_ms, 7_500);
    assert_eq!(default_config.polymarket.rest_ws_fresh_ms, 1_500);
    assert_eq!(default_config.polymarket.rest_degraded_latency_ms, 2_000);
    assert_eq!(default_config.polymarket.rest_recovery_successes, 5);
    assert!(default_config.polymarket.research_join_enabled);
    assert!(default_config.polymarket.target_discovery_enabled);
    assert_eq!(default_config.polymarket.target_search_query, "Bitcoin");
    assert_eq!(default_config.polymarket.target_discovery_limit, 16);
    assert_eq!(default_config.polymarket.target_max_expiry_secs, 86_400);
    assert_eq!(default_config.polymarket.discovery_refresh_secs, 60);
    assert_eq!(default_config.polymarket.discovery_rollover_refresh_secs, 5);
    assert_eq!(default_config.polymarket.discovery_rollover_lead_secs, 45);
    assert_eq!(default_config.polymarket.discovery_rollover_grace_secs, 30);

    let sample_config = Config::load(SAMPLE_CONFIG_PATH).expect("config.yaml should load");
    assert!(sample_config.polymarket.assets.is_empty());
    assert_eq!(sample_config.polymarket.auto_markets.len(), 2);
    assert_eq!(
        sample_config.polymarket.auto_markets[0].event_slug_prefix,
        "btc-updown-5m"
    );
    assert_eq!(
        sample_config.polymarket.auto_markets[0].contract_horizon_secs,
        300
    );
    assert_eq!(
        sample_config.polymarket.auto_markets[1].event_slug_prefix,
        "btc-updown-15m"
    );
    assert_eq!(
        sample_config.polymarket.auto_markets[1].contract_horizon_secs,
        900
    );
    assert_eq!(
        sample_config.polymarket.gamma_api_url,
        "https://gamma-api.polymarket.com"
    );
    assert_eq!(
        sample_config.polymarket.resolved_assets_path,
        "logs/polymarket_resolved_assets_v1.json"
    );
    assert_eq!(sample_config.polymarket.idle_timeout_ms, 30_000);
    assert_eq!(sample_config.polymarket.max_research_quote_age_ms, 2_000);
    assert_eq!(sample_config.polymarket.latest_snapshot_interval_ms, 250);
    assert_eq!(sample_config.polymarket.max_event_lag_ms, 5_000);
    assert_eq!(sample_config.polymarket.discovery_refresh_secs, 60);
    assert_eq!(sample_config.polymarket.discovery_rollover_refresh_secs, 5);
    assert_eq!(sample_config.polymarket.discovery_rollover_lead_secs, 45);
    assert_eq!(sample_config.polymarket.discovery_rollover_grace_secs, 30);
    assert_eq!(
        sample_config.polymarket.clob_api_url,
        "https://clob.polymarket.com"
    );
    assert_eq!(sample_config.polymarket.rest_midpoint_interval_ms, 1_000);
    assert_eq!(sample_config.polymarket.rest_timeout_ms, 3_000);
    assert_eq!(sample_config.polymarket.rest_batch_initial_size, 8);
    assert_eq!(sample_config.polymarket.rest_batch_min_size, 4);
    assert_eq!(sample_config.polymarket.rest_batch_max_size, 12);
    assert_eq!(sample_config.polymarket.rest_max_concurrency, 2);
    assert_eq!(sample_config.polymarket.rest_next_interval_ms, 3_000);
    assert_eq!(sample_config.polymarket.rest_target_interval_ms, 7_500);
    assert_eq!(sample_config.polymarket.rest_ws_fresh_ms, 1_500);
    assert_eq!(sample_config.polymarket.rest_degraded_latency_ms, 2_000);
    assert_eq!(sample_config.polymarket.rest_recovery_successes, 5);
}

#[test]
fn polymarket_asset_config_carries_research_direction_and_contract_clock() {
    let asset: PolymarketAssetConfig = serde_yaml::from_str(
        r#"
asset_id: yes-token
label: BTC-up-5m
supports_direction: Long
contract_horizon_secs: 300
contract_end_time_ms: 1784256300000
"#,
    )
    .expect("Polymarket research asset config");

    assert_eq!(
        asset.supports_direction,
        Some(PolymarketSignalDirection::Long)
    );
    assert_eq!(asset.contract_horizon_secs, Some(300));
    assert_eq!(asset.contract_end_time_ms, Some(1_784_256_300_000));
    assert_eq!(
        Config::default().polymarket.high_probability_threshold,
        0.65
    );
}

#[test]
fn sample_config_scan_minutes_include_three_minute_checkpoint() {
    let config = Config::load(SAMPLE_CONFIG_PATH).expect("config.yaml should load");

    assert_eq!(config.scan_minutes, vec![0, 3, 5, 8]);
}

#[test]
fn default_liquidity_latency_thresholds_match_ten_minute_strategy() {
    let default_config = Config::default();
    assert_eq!(default_config.liquidity.max_signal_latency_ms, 2_000);
    assert_eq!(default_config.liquidity.max_orderbook_age_ms, 5_000);

    let sample_config = Config::load(SAMPLE_CONFIG_PATH).expect("config.yaml should load");
    assert_eq!(sample_config.liquidity.max_signal_latency_ms, 2_000);
    assert_eq!(sample_config.liquidity.max_orderbook_age_ms, 5_000);
}

#[test]
fn book_ticker_rest_fallback_timeout_is_configurable_for_slow_networks() {
    let default_config = Config::default();
    assert_eq!(
        default_config
            .liquidity
            .book_ticker_rest_fallback_timeout_ms,
        3_000
    );
    assert_eq!(
        default_config.liquidity.agg_trade_rest_fallback_timeout_ms,
        3_000
    );

    let sample_config = Config::load(SAMPLE_CONFIG_PATH).expect("config.yaml should load");
    assert_eq!(
        sample_config.liquidity.book_ticker_rest_fallback_timeout_ms,
        3_000
    );
    assert_eq!(
        sample_config.liquidity.agg_trade_rest_fallback_timeout_ms,
        3_000
    );
}

#[test]
fn wall_state_save_interval_is_throttled_by_default() {
    let default_config = Config::default();
    assert_eq!(default_config.liquidity.wall_state_save_interval_secs, 30);

    let sample_config = Config::load(SAMPLE_CONFIG_PATH).expect("config.yaml should load");
    assert_eq!(sample_config.liquidity.wall_state_save_interval_secs, 30);
}

#[test]
fn agg_trade_websocket_idle_timeout_is_separate_from_execution_latency_gate() {
    let default_config = Config::default();
    assert_eq!(default_config.liquidity.max_signal_latency_ms, 2_000);
    assert_eq!(
        default_config.liquidity.agg_trade_rest_fallback_stale_ms,
        2_000
    );
    assert_eq!(
        default_config.liquidity.agg_trade_ws_idle_timeout_ms,
        30_000
    );
    assert_eq!(
        default_config.liquidity.agg_trade_rest_fallback_stale_ms,
        2_000
    );

    let sample_config = Config::load(SAMPLE_CONFIG_PATH).expect("config.yaml should load");
    assert_eq!(sample_config.liquidity.max_signal_latency_ms, 2_000);
    assert_eq!(
        sample_config.liquidity.agg_trade_rest_fallback_stale_ms,
        2_000
    );
    assert_eq!(sample_config.liquidity.agg_trade_ws_idle_timeout_ms, 30_000);
    assert_eq!(
        sample_config.liquidity.agg_trade_rest_fallback_stale_ms,
        2_000
    );
}

#[test]
fn liquidity_websocket_idle_timeouts_are_separate_from_execution_latency_gate() {
    let default_config = Config::default();
    assert_eq!(default_config.liquidity.max_signal_latency_ms, 2_000);
    assert_eq!(default_config.liquidity.depth_ws_idle_timeout_ms, 30_000);
    assert_eq!(
        default_config.liquidity.book_ticker_ws_idle_timeout_ms,
        30_000
    );

    let sample_config = Config::load(SAMPLE_CONFIG_PATH).expect("config.yaml should load");
    assert_eq!(sample_config.liquidity.max_signal_latency_ms, 2_000);
    assert_eq!(sample_config.liquidity.depth_ws_idle_timeout_ms, 30_000);
    assert_eq!(
        sample_config.liquidity.book_ticker_ws_idle_timeout_ms,
        30_000
    );
}

#[test]
fn liquidity_snapshots_are_coalesced_on_refresh_tick_by_default() {
    let default_config = Config::default();
    assert!(!default_config.liquidity.event_driven_signals);

    let sample_config = Config::load(SAMPLE_CONFIG_PATH).expect("config.yaml should load");
    assert!(!sample_config.liquidity.event_driven_signals);
}

#[test]
fn path_risk_v2_feature_tape_is_explicitly_configurable_and_research_only() {
    let default_config = Config::default();
    assert!(!default_config.liquidity.path_risk_v2_feature_tape_enabled);
    assert_eq!(
        default_config.liquidity.path_risk_v2_feature_tape_csv_path,
        "logs/path_risk_v2_feature_tape_v1.csv"
    );
    assert_eq!(
        default_config
            .liquidity
            .path_risk_v2_feature_tape_state_path,
        "logs/path_risk_v2_feature_tape_state_v1.json"
    );
    assert_eq!(
        default_config
            .liquidity
            .path_risk_v2_settlement_tape_csv_path,
        "logs/path_risk_v2_settlement_tape_v1.csv"
    );
    assert_eq!(
        default_config.liquidity.path_risk_v2_settlement_grace_ms,
        5_000
    );
    assert_eq!(
        default_config.liquidity.path_risk_v2_max_observation_age_ms,
        2_000
    );

    let sample_config = Config::load(SAMPLE_CONFIG_PATH).expect("config.yaml should load");
    assert!(sample_config.liquidity.path_risk_v2_feature_tape_enabled);
}

#[test]
fn open_interest_refresh_uses_background_retry_defaults() {
    let default_config = Config::default();
    assert_eq!(default_config.oi.refresh_interval_secs, 60);
    assert_eq!(default_config.oi.refresh_timeout_ms, 8_000);
    assert_eq!(
        default_config.oi.refresh_retry_delays_ms,
        vec![1_000, 2_000, 5_000]
    );

    let sample_config = Config::load(SAMPLE_CONFIG_PATH).expect("config.yaml should load");
    assert_eq!(sample_config.oi.refresh_interval_secs, 60);
    assert_eq!(sample_config.oi.refresh_timeout_ms, 8_000);
    assert_eq!(
        sample_config.oi.refresh_retry_delays_ms,
        vec![1_000, 2_000, 5_000]
    );
}

#[test]
fn ten_minute_pricing_research_defaults_are_shadow_only_and_configurable() {
    let config = Config::default();

    assert!(config.ten_minute_pricing.enabled);
    assert_eq!(config.ten_minute_pricing.sample_minutes, vec![0, 3, 5, 8]);
    assert_eq!(
        config.ten_minute_pricing.sample_capture_max_delay_ms,
        10_000
    );
    assert_eq!(
        config.ten_minute_pricing.source_settlement_retention_hours,
        24
    );
    assert_eq!(
        config
            .ten_minute_pricing
            .source_settlement_maintenance_interval_secs,
        60
    );
    assert_eq!(
        config
            .ten_minute_pricing
            .source_settlement_cleanup_batch_size,
        10_000
    );
    assert_eq!(
        config.ten_minute_pricing.samples_path,
        "logs/ten_minute_pricing_samples_v4.csv"
    );
    assert_eq!(
        config.ten_minute_pricing.markouts_path,
        "logs/ten_minute_pricing_markouts_v4.csv"
    );
    assert_eq!(
        config.ten_minute_pricing.pending_path,
        "logs/ten_minute_pricing_pending_v4.json"
    );
    assert!(!config.ten_minute_pricing.allow_paper);
    assert!(!config.ten_minute_pricing.allow_live);
    assert_eq!(
        config.research_outputs.ten_minute_pricing_report_template,
        "artifacts/research_runs/ten_minute_pricing_{timestamp}.json.gz"
    );
    assert_eq!(
        config.research_outputs.poly_two_leg_report_template,
        "artifacts/research_runs/poly_two_leg_report_{timestamp}.json.gz"
    );
}

#[test]
fn poly_two_leg_research_defaults_are_shadow_only_and_configurable() {
    let config = Config::default();

    assert!(config.poly_two_leg_research.enabled);
    assert_eq!(
        config.poly_two_leg_research.sample_minutes,
        vec![0, 3, 5, 8]
    );
    assert_eq!(config.poly_two_leg_research.quote_max_age_ms, 2_000);
    assert_eq!(config.poly_two_leg_research.phase_capture_delay_ms, 5_000);
    assert_eq!(config.poly_two_leg_research.phase_finalize_after_ms, 50_000);
    assert_eq!(
        config.poly_two_leg_research.contract_clock_tolerance_ms,
        1_000
    );
    assert_eq!(
        config.poly_two_leg_research.samples_path,
        "logs/poly_two_leg_samples_v4.csv"
    );
    assert_eq!(
        config.poly_two_leg_research.markouts_path,
        "logs/poly_two_leg_markouts_v4.csv"
    );
    assert_eq!(
        config.poly_two_leg_research.pending_path,
        "logs/poly_two_leg_pending_v3.json"
    );
    assert!(!config.poly_two_leg_research.allow_paper);
    assert!(!config.poly_two_leg_research.allow_live);
    let governance = &config.poly_two_leg_research.governance;
    assert!(governance.enabled);
    assert_eq!(governance.min_calibration_events, 300);
    assert_eq!(governance.min_calibration_hours, 72);
    assert_eq!(governance.min_events_per_utc_session, 50);
    assert_eq!(governance.min_future_events, 500);
    assert_eq!(governance.min_future_windows, 30);
    assert_eq!(governance.max_ece, 0.04);
    assert_eq!(governance.min_positive_edge_window_ratio, 0.75);
    assert!(governance.require_positive_ev_ci_lower);
    assert!(governance.require_positive_edge_ci_lower);
    assert!(!governance.auto_register_paper);
    assert!(!governance.auto_register_live);

    let sample = Config::load(SAMPLE_CONFIG_PATH).expect("config.yaml should load");
    assert_eq!(sample.poly_two_leg_research, config.poly_two_leg_research);
}

#[test]
fn default_kline_structure_matches_35k_plan() {
    let default_config = Config::default();
    assert_eq!(default_config.kline_structure.window, 35);
    assert_eq!(default_config.kline_structure.probe_bars, 3);
    assert_eq!(default_config.kline_structure.swing_left_right, 2);
    assert_eq!(default_config.kline_structure.min_sweep_bps, 3.0);
    assert_eq!(default_config.kline_structure.min_quality_for_b, 55);
    assert_eq!(default_config.kline_structure.min_quality_for_a, 70);

    let sample_config = Config::load(SAMPLE_CONFIG_PATH).expect("config.yaml should load");
    assert_eq!(sample_config.kline_structure.window, 35);
    assert_eq!(sample_config.kline_structure.probe_bars, 3);
    assert_eq!(sample_config.kline_structure.swing_left_right, 2);
    assert_eq!(sample_config.kline_structure.min_sweep_bps, 3.0);
    assert_eq!(sample_config.kline_structure.min_quality_for_b, 55);
    assert_eq!(sample_config.kline_structure.min_quality_for_a, 70);
}

#[test]
fn default_alpha_config_is_not_a_strategy_switchboard() {
    let default_config = Config::default();

    assert_eq!(default_config.alpha.evaluation_interval_ms, 500);
    assert_eq!(default_config.alpha.registration_warmup_secs, 60);
    assert!(!default_config.alpha.restore_pending_on_startup);
    assert!(default_config.alpha.live.is_empty());
    assert!(default_config.alpha.paper.is_empty());
    assert!(default_config.alpha.research.is_empty());
    assert!(default_config.alpha.active_enabled().is_empty());
}

#[test]
fn event_window_length_is_not_runtime_configurable() {
    let value = serde_yaml::to_value(&Config::default().event_window)
        .expect("event window should serialize");

    assert!(value.get("length").is_none());
}

#[test]
fn governance_replay_slo_and_risk_reporting_have_config_boundaries() {
    let default_config = Config::default();
    assert_eq!(default_config.storage.max_file_bytes, 268_435_456);
    assert_eq!(default_config.storage.max_archives, 4);
    assert_eq!(default_config.storage.research_budget_bytes, 8_589_934_592);
    assert_eq!(
        default_config.governance.state_path,
        "artifacts/governance/alpha_governance_state.json"
    );
    assert_eq!(default_config.governance.min_win_rate, 0.65);
    assert_eq!(default_config.governance.min_split_win_rate, 0.63);
    assert_eq!(default_config.governance.demote_after_failures, 2);
    assert_eq!(default_config.replay.raw_retention_days, 90);
    assert!(default_config.replay.keep_strategy_snapshots_forever);
    assert_eq!(default_config.replay.strategy_snapshot_interval_ms, 500);
    assert_eq!(default_config.slo.artifacts_dir, "artifacts/slo");
    assert_eq!(default_config.slo.latency_warn_ms, 2_000);
    assert_eq!(
        default_config.risk_reporting.artifacts_dir,
        "artifacts/risk_reports"
    );
    assert_eq!(
        default_config.daily_report.artifacts_dir,
        "artifacts/daily_reports"
    );
    assert_eq!(default_config.daily_report.pending_overdue_minutes, 15);
    assert_eq!(
        default_config.research_outputs.artifacts_dir,
        "artifacts/research_runs"
    );
    assert!(
        default_config
            .research_outputs
            .alpha_context_edge_report_template
            .contains("{timestamp}")
    );
    assert!(
        default_config
            .research_outputs
            .forward_edge_report_template
            .contains("{window_start}")
    );

    let sample_config = Config::load(SAMPLE_CONFIG_PATH).expect("config.yaml should load");
    assert_eq!(sample_config.governance.min_win_rate, 0.65);
    assert_eq!(sample_config.governance.min_split_win_rate, 0.63);
    assert_eq!(sample_config.governance.demote_after_failures, 2);
    assert_eq!(sample_config.replay.raw_retention_days, 90);
    assert!(sample_config.replay.keep_strategy_snapshots_forever);
    assert_eq!(sample_config.slo.latency_warn_ms, 2_000);
    assert_eq!(
        sample_config.daily_report.artifacts_dir,
        "artifacts/daily_reports"
    );
    assert_eq!(sample_config.daily_report.pending_overdue_minutes, 15);
    assert_eq!(
        sample_config.research_outputs.artifacts_dir,
        "artifacts/research_runs"
    );
    assert_eq!(
        sample_config.research_outputs.forward_edge_state_path,
        "artifacts/research_runs/microstructure_edge_forward.state"
    );
}

#[test]
fn microstructure_freeze_defaults_and_sample_candidate_are_configured() {
    let default_config = Config::default();
    assert!(!default_config.microstructure_freeze.enabled);
    assert_eq!(
        default_config.microstructure_freeze.max_active_candidates,
        20
    );
    assert_eq!(
        default_config
            .microstructure_freeze
            .max_active_contexts_per_family,
        2
    );
    assert_eq!(
        default_config.microstructure_freeze.state_path,
        "logs/frozen_microstructure_validation_v3.json"
    );
    assert_eq!(
        default_config.microstructure_freeze.report_template,
        "artifacts/research_runs/frozen_validation/frozen_validation_v3_{timestamp}.json"
    );
    assert_eq!(
        default_config.microstructure_freeze.nomination.min_windows,
        3
    );
    assert_eq!(
        default_config.microstructure_freeze.nomination.min_samples,
        50
    );
    assert_eq!(default_config.microstructure_freeze.review.min_windows, 30);
    assert_eq!(default_config.microstructure_freeze.review.min_samples, 500);
    assert!(default_config.microstructure_freeze.candidates.is_empty());

    let sample_config = Config::load(SAMPLE_CONFIG_PATH).expect("config.yaml should load");
    assert!(sample_config.microstructure_freeze.enabled);
    assert_eq!(
        sample_config
            .microstructure_freeze
            .max_active_contexts_per_family,
        2
    );
    assert!(!sample_config.microstructure_freeze.auto_register_paper);
    assert!(!sample_config.microstructure_freeze.auto_register_live);
    assert_eq!(sample_config.microstructure_freeze.candidates.len(), 1);
    let candidate = &sample_config.microstructure_freeze.candidates[0];
    assert_eq!(candidate.id, "MS-CANDIDATE-001");
    assert_eq!(candidate.version, 2);
    assert_eq!(candidate.schema_version, "microstructure.v3");
    assert_eq!(candidate.feature_version, "flow6w-depth-v1");
    assert_eq!(candidate.cluster_gap_sec, 15);
    assert_eq!(candidate.flow_state, "ImpulseOnly");
    assert_eq!(candidate.cvd_trend, "Up");
    assert_eq!(candidate.depth_pressure, "SellStrengthening");
    assert_eq!(candidate.trade_side, "FollowCvd");
    assert_eq!(candidate.vp_10m_position, "InsideValueArea");
    assert_eq!(candidate.market_session, "US");
    assert_eq!(candidate.volatility_bucket, "Low");
    assert!(sample_config.microstructure_freeze.rejection.enabled);
    assert_eq!(
        sample_config
            .microstructure_freeze
            .rejection
            .min_observed_windows,
        30
    );
}

#[test]
fn sample_config_controls_alpha_strategy_layers() {
    let live: Vec<String> = Vec::new();
    let paper = vec!["MSR-REV-LONG".to_string()];
    let research: Vec<String> = Vec::new();
    let sample_config = Config::load(SAMPLE_CONFIG_PATH).expect("config.yaml should load");
    assert_eq!(sample_config.alpha.evaluation_interval_ms, 500);
    assert_eq!(sample_config.alpha.registration_warmup_secs, 60);
    assert!(!sample_config.alpha.restore_pending_on_startup);
    assert_eq!(sample_config.alpha.live, live);
    assert_eq!(sample_config.alpha.paper, paper);
    assert_eq!(sample_config.alpha.research, research);
    assert_eq!(
        sample_config.alpha.active_enabled(),
        vec!["MSR-REV-LONG".to_string()]
    );
    assert_eq!(
        sample_config.alpha.active_rule_labels(),
        vec!["MSR-REV-LONG".to_string()]
    );
    assert_eq!(
        sample_config.alpha.research_rule_labels(),
        Vec::<String>::new()
    );
    assert_eq!(sample_config.alpha.stage_for_label("R2S-HQ"), None);
    assert_eq!(sample_config.alpha.stage_for_label("R2S-ST-FAR"), None);
    assert_eq!(
        sample_config
            .alpha
            .stage_for_label("S2C-SHORT-OI-DEPTH-CVD"),
        None
    );
    assert_eq!(sample_config.alpha.stage_for_label("R2L-HQ-PB-DEEP"), None);
    assert_eq!(sample_config.alpha.stage_for_label("NO-SUCH-RULE"), None);
    let short = sample_config
        .alpha
        .rules
        .get("R2S-HQ")
        .expect("R2S-HQ override");
    assert!(!sample_config.alpha.rules.contains_key("R2S-ST-FAR"));
    assert_eq!(
        sample_config
            .alpha
            .rules
            .get("S2C-SHORT-OI-DEPTH-CVD")
            .expect("S2C-SHORT-OI-DEPTH-CVD override")
            .min_liquidity_score,
        Some(60)
    );
    assert_eq!(short.min_liquidity_score, Some(60));
}

#[test]
fn alpha_event_liquidity_tape_paths_have_defaults_and_sample_values() {
    let default_config = Config::default();
    assert_eq!(
        default_config.alert.alpha_paper_settlement_csv_path,
        "logs/alpha_paper_settlements_microstructure_v4.csv"
    );
    assert_eq!(
        default_config.alert.alpha_event_liquidity_tape_csv_path,
        "logs/alpha_event_liquidity_tape_microstructure_v2.csv"
    );
    assert_eq!(
        default_config.alert.alpha_event_liquidity_summary_csv_path,
        "logs/alpha_event_liquidity_summary_microstructure_v2.csv"
    );
    assert_eq!(
        default_config.alert.microstructure_time_windows_csv_path,
        "logs/microstructure_time_windows_v2.csv"
    );
    assert_eq!(
        default_config.alert.depth_delta_tape_csv_path,
        "logs/depth_delta_tape_v3.csv"
    );
    assert_eq!(
        default_config.alert.shadow_queue_orders_csv_path,
        "logs/shadow_queue_orders_v3.csv"
    );
    assert_eq!(
        default_config.alert.microstructure_state_samples_csv_path,
        "logs/microstructure_state_samples_v4.csv"
    );
    assert_eq!(
        default_config.alert.depth_behavior_windows_csv_path,
        "logs/depth_behavior_windows_v3.csv"
    );
    assert_eq!(
        default_config.alert.microstructure_markouts_csv_path,
        "logs/microstructure_markouts_v4.csv"
    );
    assert!(default_config.microstructure_samples.enabled);
    assert_eq!(default_config.microstructure_samples.interval_secs, 5);
    assert_eq!(default_config.microstructure_samples.cycle_hours, 5);
    assert_eq!(
        default_config
            .microstructure_samples
            .depth_behavior_window_secs,
        vec![1, 5, 30, 60]
    );
    assert_eq!(
        default_config
            .microstructure_samples
            .depth_delta_tape_max_bytes,
        268_435_456
    );
    assert_eq!(
        default_config
            .microstructure_samples
            .depth_delta_tape_max_archives,
        4
    );
    assert!(
        default_config
            .microstructure_samples
            .depth_compact_archive_enabled
    );
    assert_eq!(
        default_config
            .microstructure_samples
            .depth_compact_archive_root,
        "artifacts/research_streams/depth_compact_v1"
    );
    assert_eq!(
        default_config
            .microstructure_samples
            .depth_compact_retention_days,
        7
    );
    assert_eq!(
        default_config.microstructure_samples.markout_horizons_secs,
        vec![30, 60, 180, 300, 600]
    );

    let sample_config = Config::load(SAMPLE_CONFIG_PATH).expect("config.yaml should load");
    assert_eq!(
        sample_config.alert.alpha_paper_settlement_csv_path,
        "logs/alpha_paper_settlements_microstructure_v4.csv"
    );
    assert_eq!(
        sample_config.alert.alpha_event_liquidity_tape_csv_path,
        "logs/alpha_event_liquidity_tape_microstructure_v2.csv"
    );
    assert_eq!(
        sample_config.alert.alpha_event_liquidity_summary_csv_path,
        "logs/alpha_event_liquidity_summary_microstructure_v2.csv"
    );
    assert_eq!(
        sample_config.alert.microstructure_time_windows_csv_path,
        "logs/microstructure_time_windows_v2.csv"
    );
    assert_eq!(
        sample_config.alert.depth_delta_tape_csv_path,
        "logs/depth_delta_tape_v3.csv"
    );
    assert_eq!(
        sample_config.alert.shadow_queue_orders_csv_path,
        "logs/shadow_queue_orders_v3.csv"
    );
    assert_eq!(
        sample_config.alert.microstructure_state_samples_csv_path,
        "logs/microstructure_state_samples_v4.csv"
    );
    assert_eq!(
        sample_config.alert.depth_behavior_windows_csv_path,
        "logs/depth_behavior_windows_v3.csv"
    );
    assert_eq!(
        sample_config.alert.microstructure_markouts_csv_path,
        "logs/microstructure_markouts_v4.csv"
    );
    assert!(sample_config.microstructure_samples.enabled);
    assert_eq!(sample_config.microstructure_samples.interval_secs, 5);
    assert_eq!(sample_config.microstructure_samples.cycle_hours, 5);
    assert_eq!(
        sample_config
            .microstructure_samples
            .depth_behavior_window_secs,
        vec![1, 5, 30, 60]
    );
    assert_eq!(
        sample_config
            .microstructure_samples
            .depth_delta_tape_max_bytes,
        268_435_456
    );
    assert_eq!(
        sample_config
            .microstructure_samples
            .depth_delta_tape_max_archives,
        4
    );
    assert!(
        sample_config
            .microstructure_samples
            .depth_compact_archive_enabled
    );
    assert_eq!(
        sample_config
            .microstructure_samples
            .depth_compact_archive_root,
        "artifacts/research_streams/depth_compact_v1"
    );
    assert_eq!(
        sample_config
            .microstructure_samples
            .depth_compact_retention_days,
        7
    );
    assert_eq!(
        sample_config.microstructure_samples.markout_horizons_secs,
        vec![30, 60, 180, 300, 600]
    );
}

#[test]
fn alpha_layers_take_precedence_over_legacy_enabled() {
    let mut config = Config::default();
    config.alpha.enabled = vec!["R2L-PB-DEEP".to_string()];
    config.alpha.live = vec!["R2S-HQ".to_string()];
    config.alpha.paper = vec!["MSR-REV-LONG".to_string()];
    config.alpha.research = vec!["E3R-LONG".to_string()];

    assert_eq!(
        config.alpha.active_rule_labels(),
        vec!["R2S-HQ".to_string(), "MSR-REV-LONG".to_string()]
    );
    assert_eq!(
        config.alpha.stage_for_label("R2L-PB-DEEP"),
        None,
        "legacy enabled must not override explicit live/paper/research layers"
    );
}

#[test]
fn legacy_enabled_still_works_when_layers_are_absent() {
    let mut config = Config::default();
    config.alpha.enabled = vec!["R2S-HQ".to_string()];

    assert_eq!(
        config.alpha.active_rule_labels(),
        vec!["R2S-HQ".to_string()]
    );
    assert_eq!(
        config.alpha.stage_for_label("R2S-HQ"),
        Some(AlphaRuleStage::Live)
    );
}
