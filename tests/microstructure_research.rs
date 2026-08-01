use std::{fs, path::PathBuf};

use trading_system::research::microstructure::{
    HistoricalMicrostructureCache, HistoricalMicrostructureMinute, MicrostructureSourceCoverage,
    directional_factors,
};
use trading_system::research::microstructure_asof_reversal::{
    AsOfReversalConfig, build_asof_reversal_report,
};
use trading_system::research::microstructure_edge::{
    EdgeBaselineConfig, ForwardWindowSpec, MarkoutSchema, MicrostructureMarkoutRecord, TradeSide,
    build_edge_baseline_report, build_forward_window_edge_report, build_out_of_sample_edge_report,
    build_windowed_edge_baseline_reports, filter_recent_records, format_edge_baseline_report,
    load_microstructure_markout_window, load_microstructure_markouts_csv,
};
use trading_system::research::three_state_backtest::{
    ThreeStateBacktestConfig, build_three_state_backtest_from_paths,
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
fn legacy_markout_schema_is_readable_but_excluded_from_context_conclusions() {
    let path = temp_path("legacy-markout-schema");
    let header = "sample_id,sample_time,markout_time,horizon_sec,signal_role,is_settlement_signal,settlement_horizon_sec,price,future_price,raw_markout_bps,signed_cvd_markout_bps,reversal_markout_bps,sample_type,flow_state,cvd_trend,depth_pressure,data_confidence,execution_grade";
    fs::write(
        &path,
        format!(
            "{header}\nlegacy-1,2026-07-09T01:00:00+00:00,2026-07-09T01:10:00+00:00,600,PathSignal,false,600,100,101,100,100,100,periodic,ValidContinuation,Up,Mixed,High,true\n"
        ),
    )
    .unwrap();

    let rows = load_microstructure_markouts_csv(&path).unwrap();
    assert_eq!(rows[0].schema, MarkoutSchema::Legacy);
    let report = build_edge_baseline_report(
        &rows,
        EdgeBaselineConfig {
            min_samples: 1,
            ..EdgeBaselineConfig::default()
        },
    );
    assert_eq!(report.legacy_rows, 1);
    assert_eq!(report.v2_rows, 0);
    assert_eq!(report.excluded_incomplete_context_rows, 1);
    assert!(report.groups.is_empty());
    fs::remove_file(path).unwrap();
}

#[test]
fn late_markouts_are_excluded_from_formal_edge_evaluation() {
    let mut on_time = markout(
        "2026-07-09T01:00:00Z",
        10.0,
        "ValidContinuation",
        "Up",
        "Mixed",
    );
    on_time.markout_lag_ms = Some(5_000);
    let mut late = markout(
        "2026-07-09T01:20:00Z",
        10.0,
        "ValidContinuation",
        "Up",
        "Mixed",
    );
    late.markout_lag_ms = Some(5_001);

    let report = build_edge_baseline_report(
        &[on_time, late],
        EdgeBaselineConfig {
            min_samples: 1,
            max_markout_lag_ms: 5_000,
            ..EdgeBaselineConfig::default()
        },
    );

    assert_eq!(report.evaluated_rows, 1);
    assert_eq!(report.excluded_late_markout_rows, 1);
}

#[test]
fn three_state_backtest_joins_legacy_markouts_by_sample_time() {
    let state_path = temp_path("three-state-backtest-state");
    let markout_path = temp_path("three-state-backtest-markout");
    let state_header = "sample_id,sample_time,data_confidence,execution_grade,cvd_trend,flow_state,depth_pressure,price_change_60s_bps,price_change_300s_bps,price_change_600s_bps,max_latency_ms,orderbook_age_ms,vp_10m_position";
    let state_rows = [
        "state-1,2026-07-09T01:00:00+00:00,High,true,Down,ValidContinuation,SellStrengthening,-2.0,-3.0,-4.0,100,50,InsideValueArea",
        "state-2,2026-07-09T01:10:00+00:00,High,true,Down,ValidContinuation,SellStrengthening,-2.0,-3.0,-4.0,100,50,InsideValueArea",
    ]
    .join("\n");
    fs::write(&state_path, format!("{state_header}\n{state_rows}\n")).unwrap();

    let markout_header = "sample_time,horizon_sec,raw_markout_bps,sample_type,flow_state,cvd_trend,depth_pressure,data_confidence,execution_grade";
    let markout_rows = [
        "2026-07-09T01:00:00+00:00,600,-1.0,periodic,ValidContinuation,Down,SellStrengthening,High,true",
        "2026-07-09T01:10:00+00:00,600,1.0,periodic,ValidContinuation,Down,SellStrengthening,High,true",
    ]
    .join("\n");
    fs::write(&markout_path, format!("{markout_header}\n{markout_rows}\n")).unwrap();

    let report = build_three_state_backtest_from_paths(
        std::slice::from_ref(&state_path),
        std::slice::from_ref(&markout_path),
        ThreeStateBacktestConfig {
            train_fraction: 0.5,
            ..ThreeStateBacktestConfig::default()
        },
    )
    .expect("historical backtest should join legacy markouts");

    assert_eq!(report.state_rows, 2);
    assert_eq!(report.markout_rows, 2);
    assert_eq!(report.joined_rows, 2);
    assert_eq!(report.eligible_rows, 2);
    assert_eq!(report.clustered_rows, 2);
    assert_eq!(report.train.action_reports[0].expectancy_r, 0.8);
    assert_eq!(report.evaluation.action_reports[0].expectancy_r, -1.0);

    fs::remove_file(state_path).unwrap();
    fs::remove_file(markout_path).unwrap();
}

#[test]
fn out_of_sample_evaluation_only_scores_groups_discovered_in_train_segment() {
    let mut rows = Vec::new();
    for minute in 0..4 {
        rows.push(markout(
            &format!("2026-07-09T00:{minute:02}:00+00:00"),
            10.0,
            "AbsorptionConfirmed",
            "Down",
            "Mixed",
        ));
    }
    for minute in 4..8 {
        rows.push(markout(
            &format!("2026-07-09T00:{minute:02}:00+00:00"),
            8.0,
            "AbsorptionConfirmed",
            "Down",
            "Mixed",
        ));
    }
    for minute in 4..8 {
        rows.push(markout(
            &format!("2026-07-09T00:{minute:02}:30+00:00"),
            8.0,
            "EffectiveImpulse",
            "Up",
            "Mixed",
        ));
    }

    let result = build_out_of_sample_edge_report(
        &rows,
        EdgeBaselineConfig {
            min_samples: 2,
            ..EdgeBaselineConfig::default()
        },
        1.0 / 3.0,
    )
    .expect("out-of-sample report");

    assert_eq!(result.train.input_rows, 4);
    assert_eq!(result.evaluation.input_rows, 8);
    assert_eq!(result.selected_train_groups, 2);
    assert!(
        result
            .evaluation
            .groups
            .iter()
            .all(|group| group.flow_state == "AbsorptionConfirmed")
    );
    assert!(!result.evaluation.groups.is_empty());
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

fn markout(
    sample_time: &str,
    raw_markout_bps: f64,
    flow_state: &str,
    cvd_trend: &str,
    depth_pressure: &str,
) -> MicrostructureMarkoutRecord {
    MicrostructureMarkoutRecord {
        schema: MarkoutSchema::V2,
        schema_version: "microstructure.v2".to_string(),
        feature_version: "test".to_string(),
        run_id: "test-run".to_string(),
        observation_id: format!("test-run:{}", sample_time),
        event_cluster_id: format!("test-run:cluster:{}", sample_time),
        sample_id: format!("sample:{sample_time}"),
        sample_time: sample_time.to_string(),
        target_markout_time: String::new(),
        actual_markout_time: String::new(),
        markout_lag_ms: Some(0),
        horizon_sec: 600,
        raw_markout_bps,
        sample_type: "periodic".to_string(),
        flow_state: flow_state.to_string(),
        cvd_trend: cvd_trend.to_string(),
        depth_pressure: depth_pressure.to_string(),
        research_action: "Unknown".to_string(),
        research_direction: "None".to_string(),
        research_reason: "Unknown".to_string(),
        data_confidence: "High".to_string(),
        execution_grade: true,
        vp_10m_poc: None,
        vp_10m_position: "InsideValueArea".to_string(),
        vp_10m_delta: None,
        market_session: "Asia".to_string(),
        volatility_60s_bps: Some(3.0),
        sample_latency_ms: Some(100),
        sample_orderbook_age_ms: Some(50),
    }
}

#[test]
fn edge_baseline_report_compares_condition_ev_to_same_hour_market_baseline() {
    let rows = vec![
        markout(
            "2026-07-09T01:00:00+00:00",
            10.0,
            "AbsorptionConfirmed",
            "Down",
            "Mixed",
        ),
        markout(
            "2026-07-09T01:01:00+00:00",
            8.0,
            "AbsorptionConfirmed",
            "Down",
            "Mixed",
        ),
        markout(
            "2026-07-09T01:02:00+00:00",
            -5.0,
            "EffectiveImpulse",
            "Up",
            "Mixed",
        ),
        markout(
            "2026-07-09T01:03:00+00:00",
            6.0,
            "ImpulseOnly",
            "Up",
            "Mixed",
        ),
    ];

    let report = build_edge_baseline_report(
        &rows,
        EdgeBaselineConfig {
            min_samples: 2,
            cluster_gap_sec: 15,
            high_confidence_only: true,
            execution_grade_only: true,
            max_markout_lag_ms: 5_000,
        },
    );

    let sell_absorption_reversal = report
        .groups
        .iter()
        .find(|group| {
            group.flow_state == "AbsorptionConfirmed"
                && group.cvd_trend == "Down"
                && group.trade_side == TradeSide::ReverseCvd
        })
        .expect("sell absorption reversal group");

    assert_eq!(sell_absorption_reversal.samples, 2);
    assert_eq!(sell_absorption_reversal.wins, 2);
    assert!((sell_absorption_reversal.condition_ev_r - 0.8).abs() < 1e-9);
    assert!((sell_absorption_reversal.baseline_ev_r - 0.35).abs() < 1e-9);
    assert!((sell_absorption_reversal.edge_vs_baseline_r - 0.45).abs() < 1e-9);
}

#[test]
fn edge_report_clusters_overlapping_rows_and_reports_block_stability() {
    let mut rows = Vec::new();
    for time in ["00:00:00", "00:00:05", "00:00:10", "00:00:30"] {
        rows.push(markout(
            &format!("2026-07-09T{time}+00:00"),
            10.0,
            "AbsorptionConfirmed",
            "Down",
            "Mixed",
        ));
    }
    rows.push(markout(
        "2026-07-09T00:01:00+00:00",
        -10.0,
        "EffectiveImpulse",
        "Up",
        "Mixed",
    ));

    let report = build_edge_baseline_report(
        &rows,
        EdgeBaselineConfig {
            min_samples: 2,
            cluster_gap_sec: 15,
            high_confidence_only: true,
            execution_grade_only: true,
            max_markout_lag_ms: 5_000,
        },
    );
    let group = report
        .groups
        .iter()
        .find(|group| {
            group.flow_state == "AbsorptionConfirmed" && group.trade_side == TradeSide::ReverseCvd
        })
        .expect("clustered absorption group");

    assert_eq!(report.evaluated_rows, 5);
    assert_eq!(report.clustered_rows, 3);
    assert_eq!(group.raw_samples, 4);
    assert_eq!(group.samples, 2);
    assert_eq!(group.distinct_10m_blocks, 1);
    assert_eq!(group.two_hour_windows, 1);
    assert_eq!(group.positive_edge_windows, 1);
    assert_eq!(group.positive_edge_window_ratio, 1.0);
    assert!(group.edge_ci_lower_r.is_finite());
    assert!(group.edge_ci_upper_r.is_finite());
    let formatted = format_edge_baseline_report(&report, 10);
    assert!(formatted.contains("事件簇="));
    assert!(formatted.contains("cluster_gap=15s"));
    assert!(formatted.contains("95%CI="));
    assert!(formatted.contains("正窗="));

    let wider_cluster_report = build_edge_baseline_report(
        &rows,
        EdgeBaselineConfig {
            cluster_gap_sec: 30,
            ..EdgeBaselineConfig::default()
        },
    );
    assert_eq!(wider_cluster_report.clustered_rows, 2);
}

#[test]
fn edge_report_marks_only_cross_window_positive_confident_groups_as_stable() {
    let mut rows = Vec::new();
    for hour in [0, 2, 4] {
        rows.push(markout(
            &format!("2026-07-09T{hour:02}:00:00+00:00"),
            10.0,
            "AbsorptionConfirmed",
            "Down",
            "Mixed",
        ));
        rows.push(markout(
            &format!("2026-07-09T{hour:02}:01:00+00:00"),
            -10.0,
            "EffectiveImpulse",
            "Up",
            "Mixed",
        ));
    }

    let report = build_edge_baseline_report(
        &rows,
        EdgeBaselineConfig {
            min_samples: 3,
            cluster_gap_sec: 15,
            high_confidence_only: true,
            execution_grade_only: true,
            max_markout_lag_ms: 5_000,
        },
    );
    let group = report
        .groups
        .iter()
        .find(|group| {
            group.flow_state == "AbsorptionConfirmed" && group.trade_side == TradeSide::ReverseCvd
        })
        .expect("stable absorption group");

    assert_eq!(group.two_hour_windows, 3);
    assert_eq!(group.positive_edge_window_ratio, 1.0);
    assert!(group.condition_ev_r > 0.0);
    assert!(group.edge_vs_baseline_r > 0.0);
    assert!(group.edge_ci_lower_r > 0.0);
    assert!(group.stable_candidate);
}

#[test]
fn markout_loader_preserves_sample_join_key_and_market_context() {
    let path = std::env::temp_dir().join(format!(
        "markout_context_{}_{}.csv",
        std::process::id(),
        chrono::Utc::now().timestamp_nanos_opt().unwrap_or_default()
    ));
    fs::write(
        &path,
        concat!(
            "sample_id,sample_time,target_markout_time,actual_markout_time,markout_lag_ms,horizon_sec,raw_markout_bps,sample_type,flow_state,cvd_trend,depth_pressure,data_confidence,execution_grade,vp_10m_poc,vp_10m_position,vp_10m_delta,market_session,volatility_60s_bps,sample_latency_ms,sample_orderbook_age_ms\n",
            "cycle:1:periodic,2026-07-10T00:00:00Z,2026-07-10T00:10:00Z,2026-07-10T00:10:00.250Z,250,600,4.2,periodic,AbsorptionConfirmed,Down,Mixed,High,true,62000.0,InsideValueArea,-12.5,Asia,3.4,180,90\n"
        ),
    )
    .expect("write context markout");

    let rows = load_microstructure_markouts_csv(&path).expect("load context markout");
    let row = &rows[0];
    assert_eq!(row.sample_id, "cycle:1:periodic");
    assert_eq!(row.target_markout_time, "2026-07-10T00:10:00Z");
    assert_eq!(row.actual_markout_time, "2026-07-10T00:10:00.250Z");
    assert_eq!(row.markout_lag_ms, Some(250));
    assert_eq!(row.vp_10m_position, "InsideValueArea");
    assert_eq!(row.market_session, "Asia");
    assert_eq!(row.volatility_60s_bps, Some(3.4));
    assert_eq!(row.sample_latency_ms, Some(180));
    assert_eq!(row.sample_orderbook_age_ms, Some(90));

    let _ = fs::remove_file(path);
}

#[test]
fn markout_loader_reads_v3_observation_lineage_without_downgrading_schema() {
    let path = temp_path("markout-v3-lineage");
    fs::write(
        &path,
        concat!(
            "schema_version,feature_version,run_id,observation_id,event_cluster_id,sample_id,sample_time,target_markout_time,actual_markout_time,markout_lag_ms,horizon_sec,raw_markout_bps,sample_type,flow_state,cvd_trend,depth_pressure,data_confidence,execution_grade,vp_10m_poc,vp_10m_position,vp_10m_delta,market_session,volatility_60s_bps,sample_latency_ms,sample_orderbook_age_ms\n",
            "microstructure.v3,flow6w-depth-v1,run-1,run-1:obs-1,run-1:cluster:1,obs-1,2026-07-10T00:00:00Z,2026-07-10T00:10:00Z,2026-07-10T00:10:00Z,0,600,4.2,periodic,AbsorptionConfirmed,Down,Mixed,High,true,62000.0,InsideValueArea,-12.5,Asia,3.4,180,90\n"
        ),
    )
    .unwrap();

    let rows = load_microstructure_markouts_csv(&path).unwrap();
    assert_eq!(rows[0].schema, MarkoutSchema::V3);
    assert_eq!(rows[0].run_id, "run-1");
    assert_eq!(rows[0].observation_id, "run-1:obs-1");
    assert_eq!(rows[0].event_cluster_id, "run-1:cluster:1");

    fs::remove_file(path).unwrap();
}

fn v3_markout_csv(rows: &[(&str, &str)]) -> String {
    let mut output = "schema_version,feature_version,run_id,observation_id,event_cluster_id,sample_id,sample_time,target_markout_time,actual_markout_time,markout_lag_ms,horizon_sec,raw_markout_bps,sample_type,flow_state,cvd_trend,depth_pressure,data_confidence,execution_grade,vp_10m_poc,vp_10m_position,vp_10m_delta,market_session,volatility_60s_bps,sample_latency_ms,sample_orderbook_age_ms\n".to_string();
    for (id, sample_time) in rows {
        output.push_str(&format!(
            "microstructure.v3,flow6w-depth-v1,run-1,{id},cluster-{id},{id},{sample_time},2026-07-10T03:00:00Z,2026-07-10T03:00:00Z,0,600,4.2,periodic,AbsorptionConfirmed,Down,Mixed,High,true,62000.0,InsideValueArea,-12.5,Asia,3.4,180,90\n"
        ));
    }
    output
}

#[test]
fn archive_aware_window_loader_reads_active_and_gzip_archive() {
    let root = std::env::temp_dir().join(format!(
        "markout-window-archive-{}-{}",
        std::process::id(),
        chrono::Utc::now().timestamp_nanos_opt().unwrap_or_default()
    ));
    fs::create_dir_all(&root).unwrap();
    let active = root.join("markouts.csv");
    let archive = root.join("markouts.csv.1");
    fs::write(
        &archive,
        v3_markout_csv(&[
            ("before", "2026-07-10T00:20:00Z"),
            ("archived", "2026-07-10T00:40:00Z"),
        ]),
    )
    .unwrap();
    let gzip = std::process::Command::new("gzip")
        .args(["-f", archive.to_str().unwrap()])
        .status()
        .unwrap();
    assert!(gzip.success());
    fs::write(
        &active,
        v3_markout_csv(&[
            ("active", "2026-07-10T01:20:00Z"),
            ("near-end", "2026-07-10T01:59:55Z"),
            ("boundary", "2026-07-10T02:00:00Z"),
        ]),
    )
    .unwrap();

    let loaded = load_microstructure_markout_window(&active, 1_783_643_400_000, 1_783_648_800_000)
        .expect("load rotated forward window");

    assert!(loaded.coverage.complete);
    assert_eq!(loaded.coverage.source_files.len(), 2);
    assert_eq!(loaded.records.len(), 3);
    assert!(loaded.records.iter().any(|row| row.sample_id == "archived"));
    assert!(loaded.records.iter().any(|row| row.sample_id == "active"));
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn archive_aware_window_loader_marks_missing_history_incomplete() {
    let root = std::env::temp_dir().join(format!(
        "markout-window-missing-{}-{}",
        std::process::id(),
        chrono::Utc::now().timestamp_nanos_opt().unwrap_or_default()
    ));
    fs::create_dir_all(&root).unwrap();
    let active = root.join("markouts.csv");
    fs::write(
        &active,
        v3_markout_csv(&[
            ("late", "2026-07-10T01:20:00Z"),
            ("near-end", "2026-07-10T01:59:55Z"),
            ("boundary", "2026-07-10T02:00:00Z"),
        ]),
    )
    .unwrap();

    let loaded = load_microstructure_markout_window(&active, 1_783_643_400_000, 1_783_648_800_000)
        .expect("diagnose incomplete forward window");

    assert!(!loaded.coverage.complete);
    assert!(!loaded.coverage.covers_start);
    assert!(loaded.coverage.covers_end);
    let error = loaded
        .ensure_complete()
        .expect_err("incomplete history must block frozen validation");
    assert!(error.to_string().contains("incomplete markout window"));
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn recent_record_filter_keeps_only_rows_inside_latest_sample_window() {
    let rows = vec![
        markout(
            "2026-07-09T00:00:00+00:00",
            10.0,
            "AbsorptionConfirmed",
            "Down",
            "Mixed",
        ),
        markout(
            "2026-07-09T02:00:00+00:00",
            8.0,
            "AbsorptionConfirmed",
            "Down",
            "Mixed",
        ),
        markout(
            "2026-07-09T04:00:00+00:00",
            6.0,
            "AbsorptionConfirmed",
            "Down",
            "Mixed",
        ),
    ];

    let recent = filter_recent_records(&rows, 2);

    assert_eq!(recent.len(), 2);
    assert_eq!(recent[0].sample_time, "2026-07-09T02:00:00+00:00");
    assert_eq!(recent[1].sample_time, "2026-07-09T04:00:00+00:00");
}

#[test]
fn windowed_edge_reports_split_rows_into_fixed_utc_windows() {
    let rows = vec![
        markout(
            "2026-07-09T00:10:00+00:00",
            10.0,
            "AbsorptionConfirmed",
            "Down",
            "Mixed",
        ),
        markout(
            "2026-07-09T01:10:00+00:00",
            8.0,
            "AbsorptionConfirmed",
            "Down",
            "Mixed",
        ),
        markout(
            "2026-07-09T02:10:00+00:00",
            -7.0,
            "EffectiveImpulse",
            "Up",
            "Mixed",
        ),
        markout(
            "2026-07-09T03:10:00+00:00",
            -5.0,
            "EffectiveImpulse",
            "Up",
            "Mixed",
        ),
    ];

    let reports = build_windowed_edge_baseline_reports(
        &rows,
        EdgeBaselineConfig {
            min_samples: 2,
            cluster_gap_sec: 15,
            high_confidence_only: true,
            execution_grade_only: true,
            max_markout_lag_ms: 5_000,
        },
        2,
    );

    assert_eq!(reports.len(), 2);
    assert_eq!(reports[0].window_start, "2026-07-09T00:00:00Z");
    assert_eq!(reports[0].window_end, "2026-07-09T02:00:00Z");
    assert_eq!(reports[0].report.input_rows, 2);
    assert_eq!(reports[1].window_start, "2026-07-09T02:00:00Z");
    assert_eq!(reports[1].window_end, "2026-07-09T04:00:00Z");
    assert_eq!(reports[1].report.input_rows, 2);
}

#[test]
fn forward_window_report_uses_strict_range_and_records_schedule_metadata() {
    let rows = vec![
        markout(
            "2026-07-10T00:37:00+00:00",
            10.0,
            "AbsorptionConfirmed",
            "Down",
            "Mixed",
        ),
        markout(
            "2026-07-10T01:30:00+00:00",
            8.0,
            "AbsorptionConfirmed",
            "Down",
            "Mixed",
        ),
        markout(
            "2026-07-10T02:37:00+00:00",
            -7.0,
            "EffectiveImpulse",
            "Up",
            "Mixed",
        ),
    ];

    let report = build_forward_window_edge_report(
        &rows,
        EdgeBaselineConfig {
            min_samples: 2,
            cluster_gap_sec: 15,
            high_confidence_only: true,
            execution_grade_only: true,
            max_markout_lag_ms: 5_000,
        },
        ForwardWindowSpec {
            schedule_seed: 42,
            slot_start_ms: 1_783_641_600_000,
            random_offset_minutes: 37,
            window_start_ms: 1_783_643_820_000,
            window_end_ms: 1_783_651_020_000,
            settlement_delay_sec: 600,
            finalized_at_ms: 1_783_651_620_000,
        },
    )
    .expect("valid forward window");

    assert_eq!(report.schedule.schedule_seed, 42);
    assert_eq!(report.report_kind, "realized_edge_report");
    assert_eq!(report.signal_time_field, "sample_time");
    assert_eq!(report.schedule.slot_start, "2026-07-10T00:00:00Z");
    assert_eq!(report.schedule.random_offset_minutes, 37);
    assert_eq!(report.schedule.window_start, "2026-07-10T00:37:00Z");
    assert_eq!(report.schedule.window_end, "2026-07-10T02:37:00Z");
    assert_eq!(report.schedule.settlement_delay_sec, 600);
    assert_eq!(report.schedule.finalized_at, "2026-07-10T02:47:00Z");
    assert_eq!(report.report.input_rows, 2);
    assert_eq!(report.report.evaluated_rows, 2);
}

fn settled_asof_markout(
    sample_time: &str,
    actual_markout_time: &str,
    horizon_sec: u64,
    raw_markout_bps: f64,
    cvd_trend: &str,
    flow_state: &str,
) -> MicrostructureMarkoutRecord {
    let mut row = markout(sample_time, raw_markout_bps, flow_state, cvd_trend, "Mixed");
    row.schema = MarkoutSchema::V3;
    row.schema_version = "microstructure.v3".to_string();
    row.feature_version = "flow6w-depth-v1".to_string();
    row.horizon_sec = horizon_sec;
    row.actual_markout_time = actual_markout_time.to_string();
    row.target_markout_time = actual_markout_time.to_string();
    row
}

#[test]
fn asof_reversal_report_excludes_future_same_hour_rows_from_prior_baseline() {
    let rows = vec![
        settled_asof_markout(
            "2026-07-09T01:00:00Z",
            "2026-07-09T01:10:00Z",
            600,
            -5.0,
            "Up",
            "MeanReversionRisk",
        ),
        settled_asof_markout(
            "2026-07-09T01:20:00Z",
            "2026-07-09T01:30:00Z",
            600,
            5.0,
            "Up",
            "MeanReversionRisk",
        ),
        settled_asof_markout(
            "2026-07-09T01:40:00Z",
            "2026-07-09T01:50:00Z",
            600,
            -5.0,
            "Up",
            "MeanReversionRisk",
        ),
    ];

    let report = build_asof_reversal_report(
        &rows,
        AsOfReversalConfig {
            min_samples: 1,
            min_baseline_samples: 1,
            horizons_sec: vec![600],
            ..AsOfReversalConfig::default()
        },
    );

    let group = report
        .groups
        .iter()
        .find(|group| group.horizon_sec == 600)
        .expect("reversal group should be reported");
    assert_eq!(group.baseline_samples, 3);
    assert_eq!(group.baseline_reversal_count, 2);
    assert!((group.baseline_reversal_rate.unwrap() - (2.0 / 3.0)).abs() < f64::EPSILON);
    assert_eq!(group.last_signal_time, "2026-07-09T01:40:00Z");
}

#[test]
fn asof_reversal_report_maps_up_reverse_cvd_to_down_hypothesis() {
    let row = settled_asof_markout(
        "2026-07-09T01:00:00Z",
        "2026-07-09T01:10:00Z",
        600,
        -5.0,
        "Up",
        "MeanReversionRisk",
    );
    let report = build_asof_reversal_report(
        &[row],
        AsOfReversalConfig {
            min_samples: 1,
            min_baseline_samples: 0,
            horizons_sec: vec![600],
            ..AsOfReversalConfig::default()
        },
    );

    let group = report
        .groups
        .iter()
        .find(|group| group.trade_side == TradeSide::ReverseCvd)
        .expect("reverse CVD group should exist");
    assert_eq!(group.implied_side, "Down");
    assert_eq!(group.reversal_count, 1);
    assert_eq!(group.first_signal_time, "2026-07-09T01:00:00Z");
}

#[test]
fn asof_reversal_report_excludes_unsettled_horizons() {
    let mut row = markout(
        "2026-07-09T01:00:00Z",
        -5.0,
        "MeanReversionRisk",
        "Up",
        "Mixed",
    );
    row.schema = MarkoutSchema::V3;
    row.horizon_sec = 600;
    row.actual_markout_time.clear();
    let report = build_asof_reversal_report(
        &[row],
        AsOfReversalConfig {
            min_samples: 1,
            min_baseline_samples: 1,
            horizons_sec: vec![600],
            ..AsOfReversalConfig::default()
        },
    );

    assert_eq!(report.eligible_rows, 0);
    assert!(report.groups.is_empty());
}
