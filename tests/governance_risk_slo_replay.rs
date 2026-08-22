use trading_core::governance::{
    AlphaGovernanceDecision, AlphaGovernanceState, GovernanceThresholds, assess_rule_governance,
};
use trading_system::{
    event_contract::{EventContractPayoff, EventOutcome},
    replay::{
        ReplayEventEnvelope, ReplayEventType, load_replay_events_jsonl, replay_events_to_jsonl,
        sort_replay_events, verify_no_future_inputs,
    },
    settlement::SettlementHealth,
    slo::{FeedObservation, FeedSloSummary, load_feed_observations_jsonl, summarize_feed_slo},
};

use trading_research::{
    daily_report::{
        DailyReportInput, PendingSettlementSummary, build_daily_report, write_daily_report_json,
    },
    ops_report::{OpsReportInput, build_ops_report, format_ops_report},
    risk_report::{
        StrategyOutcome, calculate_strategy_risk_metrics, format_r2s_hq_diagnostic_report,
        format_strategy_risk_report, load_paper_outcomes_from_csv, write_strategy_risk_report,
    },
};
use trading_runtime::risk_report::classify_paper_loss;

#[test]
fn event_contract_payoff_is_shared_as_positive_point_eight_and_negative_one() {
    let payoff = EventContractPayoff::standard();

    assert_eq!(payoff.realized_r(EventOutcome::Win), 0.8);
    assert_eq!(payoff.realized_r(EventOutcome::Loss), -1.0);
    assert_eq!(payoff.realized_r(EventOutcome::Flat), -1.0);
    assert!((payoff.expectancy_r(0.5) + 0.1).abs() < 1e-9);
}

#[test]
fn paper_csv_loader_uses_realized_event_contract_r() {
    let path = std::env::temp_dir().join(format!(
        "paper_risk_{}_{}.csv",
        std::process::id(),
        chrono::Utc::now().timestamp_nanos_opt().unwrap_or_default()
    ));
    std::fs::write(
        &path,
        concat!(
            "signal_time,alpha,return_bps,outcome,event_result_r,win\n",
            "10:00:00,R2S-HQ,8.0,WIN,9.0,true\n",
            "10:10:00,R2S-HQ,-10.0,LOSS,-1.0,false\n",
            "10:20:00,R2S-ST-FAR,\"4.0\",WIN,0.8,true\n",
        ),
    )
    .expect("write paper csv");

    let outcomes = load_paper_outcomes_from_csv(&path).expect("load paper csv");

    assert_eq!(outcomes.len(), 3);
    assert_eq!(outcomes[0], StrategyOutcome::new("R2S-HQ", 0.8, 0.0, 0.0));
    assert_eq!(outcomes[1], StrategyOutcome::new("R2S-HQ", -1.0, 0.0, 0.0));
    assert_eq!(
        outcomes[2],
        StrategyOutcome::new("R2S-ST-FAR", 0.8, 0.0, 0.0)
    );

    let _ = std::fs::remove_file(path);
}

#[test]
fn paper_csv_loader_excludes_late_invalid_settlements() {
    let path = std::env::temp_dir().join(format!(
        "paper_risk_late_{}_{}.csv",
        std::process::id(),
        chrono::Utc::now().timestamp_nanos_opt().unwrap_or_default()
    ));
    std::fs::write(
        &path,
        concat!(
            "signal_time,alpha,return_bps,outcome,event_result_r,win,timely\n",
            "10:00:00,R2S-HQ,8.0,WIN,0.8,true,true\n",
            "10:10:00,R2S-HQ,-12.0,INVALID_LATE,,,false\n",
        ),
    )
    .expect("write paper csv");

    let outcomes = load_paper_outcomes_from_csv(&path).expect("load paper csv");

    assert_eq!(
        outcomes,
        vec![StrategyOutcome::new("R2S-HQ", 0.8, 0.0, 0.0)]
    );
    let _ = std::fs::remove_file(path);
}

#[test]
fn paper_csv_loader_reads_mfe_mae_bps_with_fixed_event_results() {
    let path = std::env::temp_dir().join(format!(
        "paper_risk_mfe_{}_{}.csv",
        std::process::id(),
        chrono::Utc::now().timestamp_nanos_opt().unwrap_or_default()
    ));
    std::fs::write(
        &path,
        concat!(
            "signal_time,settle_time,alpha,direction,scan_minute,return_bps,mfe_bps,mae_bps,outcome,event_result_r,win,liquidity_summary\n",
            "10:00:00,10:10:00,R2S-HQ,偏空,3,8.0,12.0,-4.0,WIN,0.8,true,\"cvd=Down depth=SellStrengthening VP=10m:位置=价值区内\"\n",
            "10:20:00,10:30:00,R2S-HQ,偏空,4,-14.0,5.0,-18.0,LOSS,-1.0,false,\"cvd=Down depth=SellStrengthening\"\n",
        ),
    )
    .expect("write paper csv");

    let outcomes = load_paper_outcomes_from_csv(&path).expect("load paper csv");

    assert_eq!(outcomes.len(), 2);
    assert_eq!(outcomes[0], StrategyOutcome::new("R2S-HQ", 0.8, 12.0, -4.0));
    assert_eq!(
        outcomes[1],
        StrategyOutcome::new("R2S-HQ", -1.0, 5.0, -18.0)
    );
    let _ = std::fs::remove_file(path);
}

#[test]
fn paper_loss_classifier_labels_common_failure_modes() {
    assert_eq!(
        classify_paper_loss(
            "LOSS",
            -1.0,
            0.8,
            -1.2,
            Some(-0.15),
            "Ready",
            "-",
            "cvd=Down depth=SellStrengthening VP=10m:位置=价值区下方"
        ),
        "反抽"
    );
    assert_eq!(
        classify_paper_loss(
            "LOSS",
            -1.0,
            0.0,
            -1.0,
            Some(-0.25),
            "Ready",
            "-",
            "cvd=Down depth=SellStrengthening"
        ),
        "追尾"
    );
    assert_eq!(
        classify_paper_loss(
            "LOSS",
            -1.0,
            0.0,
            -1.0,
            Some(0.4),
            "Ready",
            "CVD is counter to short alpha",
            "cvd=Up depth=BuyStrengthening"
        ),
        "盘口背离"
    );
    assert_eq!(
        classify_paper_loss("LOSS", -1.0, 0.0, -1.0, Some(0.4), "Stale", "-", "cvd=Down"),
        "数据不健康"
    );
}

#[test]
fn r2s_hq_diagnostic_report_groups_by_minute_and_liquidity_context() {
    let path = std::env::temp_dir().join(format!(
        "paper_r2s_hq_report_{}_{}.csv",
        std::process::id(),
        chrono::Utc::now().timestamp_nanos_opt().unwrap_or_default()
    ));
    std::fs::write(
        &path,
        concat!(
            "signal_time,settle_time,alpha,direction,market_regime_label,market_regime_confidence,market_regime_direction,scan_minute,return_bps,mfe_bps,mae_bps,outcome,event_result_r,loss_category,liquidity_summary\n",
            "10:00:00,10:10:00,R2S-HQ,偏空,向下破位,82,偏空,3,8.0,12.0,-2.0,WIN,0.8,-,\"cvd=Down depth=SellStrengthening liquidation=支持偏空 VP=10m:位置=价值区内\"\n",
            "10:20:00,10:30:00,R2S-HQ,偏空,下跌趋势,74,偏空,3,-10.0,1.0,-10.0,LOSS,-1.0,追尾,\"cvd=Down depth=Mixed liquidation=中性 VP=10m:位置=价值区下方\"\n",
            "10:40:00,10:50:00,R2S-ST-FAR,偏空,向下破位,80,偏空,3,8.0,8.0,-1.0,WIN,0.8,-,\"cvd=Down depth=SellStrengthening\"\n",
        ),
    )
    .expect("write paper csv");

    let output = format_r2s_hq_diagnostic_report(&path).expect("format r2s report");

    assert!(output.contains("R2S-HQ专属报告"));
    assert!(output.contains("总样本=2"));
    assert!(output.contains("分钟=3"));
    assert!(output.contains("按市场状态"));
    assert!(output.contains("市场=向下破位"));
    assert!(output.contains("市场=下跌趋势"));
    assert!(output.contains("深度=SellStrengthening"));
    assert!(output.contains("VP=下方"));
    assert!(output.contains("亏损分类"));
    assert!(output.contains("追尾=1"));
    let _ = std::fs::remove_file(path);
}

#[test]
fn risk_metrics_report_expectancy_streak_drawdown_and_profit_factor() {
    let outcomes = vec![
        StrategyOutcome::new("R2S-HQ", 0.8, 0.6, -0.2),
        StrategyOutcome::new("R2S-HQ", -1.0, 0.1, -1.0),
        StrategyOutcome::new("R2S-HQ", -1.0, 0.2, -1.0),
        StrategyOutcome::new("R2S-HQ", 0.8, 1.1, -0.3),
    ];

    let metrics = calculate_strategy_risk_metrics("R2S-HQ", &outcomes);

    assert_eq!(metrics.samples, 4);
    assert_eq!(metrics.wins, 2);
    assert_eq!(metrics.losses, 2);
    assert!((metrics.win_rate - 0.5).abs() < 1e-9);
    assert!((metrics.expectancy_r + 0.1).abs() < 1e-9);
    assert_eq!(metrics.max_losing_streak, 2);
    assert!((metrics.max_drawdown_r - 2.0).abs() < 1e-9);
    assert!((metrics.profit_factor - 0.8).abs() < 1e-9);
    assert!((metrics.mean_mfe_bps - 0.5).abs() < 1e-9);
    assert!((metrics.mean_mae_bps + 0.625).abs() < 1e-9);
}

#[test]
fn governance_recommends_live_demotion_after_two_failed_evaluations() {
    let outcomes = vec![
        StrategyOutcome::new("R2S-HQ", -1.0, 0.2, -1.0),
        StrategyOutcome::new("R2S-HQ", 0.8, 0.9, -0.1),
        StrategyOutcome::new("R2S-HQ", -1.0, 0.1, -1.0),
        StrategyOutcome::new("R2S-HQ", -1.0, 0.2, -1.0),
    ];
    let metrics = calculate_strategy_risk_metrics("R2S-HQ", &outcomes);
    let state = AlphaGovernanceState::live("R2S-HQ").with_consecutive_failures(1);

    let thresholds = GovernanceThresholds {
        min_samples: 4,
        ..GovernanceThresholds::strict()
    };

    let assessment = assess_rule_governance(&state, &metrics, &thresholds);

    assert_eq!(assessment.decision, AlphaGovernanceDecision::DemoteToPaper);
    assert_eq!(assessment.consecutive_failures, 2);
    assert!(
        assessment
            .reasons
            .iter()
            .any(|reason| reason.contains("win rate"))
    );
}

#[test]
fn slo_summary_calculates_availability_and_tail_latency() {
    let observations = vec![
        FeedObservation::ok(100),
        FeedObservation::ok(200),
        FeedObservation::missing(),
        FeedObservation::ok(400),
        FeedObservation::ok(800),
    ];

    let summary = summarize_feed_slo("price", &observations);

    assert_eq!(summary.feed, "price");
    assert_eq!(summary.total_observations, 5);
    assert_eq!(summary.available_observations, 4);
    assert!((summary.availability - 0.8).abs() < 1e-9);
    assert_eq!(summary.p50_latency_ms, Some(200));
    assert_eq!(summary.p95_latency_ms, Some(800));
    assert_eq!(summary.p99_latency_ms, Some(800));
    assert_eq!(summary.max_latency_ms, Some(800));
}

#[test]
fn replay_events_sort_by_receive_time_then_sequence_and_reject_future_inputs() {
    let mut events = vec![
        ReplayEventEnvelope::new(2, ReplayEventType::Depth, 1_000, 1_030),
        ReplayEventEnvelope::new(1, ReplayEventType::Price, 990, 1_020),
        ReplayEventEnvelope::new(3, ReplayEventType::OpenInterest, 1_200, 1_500),
    ];

    sort_replay_events(&mut events);

    assert_eq!(events[0].sequence, 1);
    assert_eq!(events[1].sequence, 2);
    assert_eq!(events[2].sequence, 3);
    assert!(verify_no_future_inputs(1_040, &events[..2]).is_ok());
    assert!(verify_no_future_inputs(1_040, &events).is_err());
}

#[test]
fn replay_events_round_trip_through_jsonl_for_offline_verification() {
    let path = std::env::temp_dir().join(format!(
        "replay_events_{}_{}.jsonl",
        std::process::id(),
        chrono::Utc::now().timestamp_nanos_opt().unwrap_or_default()
    ));
    let events = vec![
        ReplayEventEnvelope::new(1, ReplayEventType::Price, 1_000, 1_020),
        ReplayEventEnvelope::new(2, ReplayEventType::Depth, 1_000, 1_030),
    ];
    std::fs::write(&path, replay_events_to_jsonl(&events).expect("jsonl")).expect("write jsonl");

    let loaded = load_replay_events_jsonl(&path).expect("load replay events");

    assert_eq!(loaded, events);
    let _ = std::fs::remove_file(path);
}

#[test]
fn feed_slo_summary_is_serializable_for_daily_artifacts() {
    let summary = FeedSloSummary {
        feed: "liquidation".to_string(),
        total_observations: 2,
        available_observations: 1,
        availability: 0.5,
        p50_latency_ms: Some(300),
        p95_latency_ms: Some(300),
        p99_latency_ms: Some(300),
        max_latency_ms: Some(300),
        disconnects: 1,
        dropped_events: 0,
    };

    let json = serde_json::to_string(&summary).expect("slo summary should serialize");

    assert!(json.contains("\"feed\":\"liquidation\""));
    assert!(json.contains("\"availability\":0.5"));
}

#[test]
fn feed_slo_batch_metrics_preserve_legacy_observation_compatibility() {
    let observation = FeedObservation::batch_summary(1_200, 12, 72, 68, 6, 4);
    let encoded = serde_json::to_string(&observation).expect("batch SLO JSON");
    assert!(encoded.contains("\"request_count\":12"));
    assert!(encoded.contains("\"requested_assets\":72"));
    assert!(encoded.contains("\"returned_assets\":68"));
    assert!(encoded.contains("\"batch_size\":6"));
    assert!(encoded.contains("\"retry_count\":4"));

    let legacy: FeedObservation =
        serde_json::from_str(r#"{"latency_ms":100,"disconnected":false,"dropped_events":0}"#)
            .expect("legacy SLO observation");
    assert_eq!(legacy.request_count, None);
    assert_eq!(legacy.requested_assets, None);
    assert_eq!(legacy.returned_assets, None);
    assert_eq!(legacy.batch_size, None);
    assert_eq!(legacy.retry_count, None);
}

#[test]
fn slo_observations_load_from_jsonl_for_daily_reports() {
    let path = std::env::temp_dir().join(format!(
        "slo_observations_{}_{}.jsonl",
        std::process::id(),
        chrono::Utc::now().timestamp_nanos_opt().unwrap_or_default()
    ));
    std::fs::write(
        &path,
        concat!(
            "{\"latency_ms\":100,\"disconnected\":false,\"dropped_events\":0}\n",
            "{\"latency_ms\":null,\"disconnected\":true,\"dropped_events\":2}\n"
        ),
    )
    .expect("write slo jsonl");

    let observations = load_feed_observations_jsonl(&path).expect("load slo jsonl");

    assert_eq!(observations.len(), 2);
    assert_eq!(observations[0], FeedObservation::ok(100));
    assert_eq!(observations[1].dropped_events, 2);
    let _ = std::fs::remove_file(path);
}

#[test]
fn slo_observations_recover_adjacent_complete_json_values() {
    let path = std::env::temp_dir().join(format!(
        "slo_adjacent_observations_{}_{}.jsonl",
        std::process::id(),
        chrono::Utc::now().timestamp_nanos_opt().unwrap_or_default()
    ));
    std::fs::write(
        &path,
        concat!(
            "{\"latency_ms\":18,\"disconnected\":false,\"dropped_events\":0}",
            "{\"latency_ms\":25,\"disconnected\":false,\"dropped_events\":0}\n"
        ),
    )
    .expect("write adjacent slo json values");

    let observations = load_feed_observations_jsonl(&path).expect("recover adjacent slo values");

    assert_eq!(
        observations,
        vec![FeedObservation::ok(18), FeedObservation::ok(25)]
    );
    let _ = std::fs::remove_file(path);
}

#[test]
fn risk_report_format_groups_by_alpha_rule() {
    let outcomes = vec![
        StrategyOutcome::new("R2S-HQ", 0.8, 0.0, 0.0),
        StrategyOutcome::new("R2S-HQ", -1.0, 0.0, 0.0),
        StrategyOutcome::new("R2S-ST-FAR", 0.8, 0.0, 0.0),
    ];

    let output = format_strategy_risk_report(&outcomes);

    assert!(output.contains("纸面风险报告"));
    assert!(output.contains("R2S-HQ"));
    assert!(output.contains("n=2"));
    assert!(output.contains("期望=-0.100R"));
    assert!(output.contains("R2S-ST-FAR"));
}

#[test]
fn risk_report_can_be_persisted_to_the_configured_artifact_dir() {
    let root =
        std::env::temp_dir().join(format!("trading-system-risk-report-{}", std::process::id()));
    let path = root.join("2026-08-07.txt");
    let outcomes = vec![StrategyOutcome::new("R2S-HQ", 0.8, 0.0, 0.0)];

    write_strategy_risk_report(&outcomes, &path).expect("write risk report");

    let output = std::fs::read_to_string(&path).expect("read risk report");
    assert!(output.contains("纸面风险报告"));
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn ops_report_combines_risk_governance_and_slo_summaries() {
    let outcomes = vec![
        StrategyOutcome::new("R2S-HQ", 0.8, 0.0, 0.0),
        StrategyOutcome::new("R2S-HQ", 0.8, 0.0, 0.0),
        StrategyOutcome::new("R2S-HQ", -1.0, 0.0, 0.0),
    ];
    let slo = vec![
        summarize_feed_slo(
            "price",
            &[FeedObservation::ok(100), FeedObservation::ok(120)],
        ),
        summarize_feed_slo(
            "liquidity",
            &[FeedObservation::ok(200), FeedObservation::missing()],
        ),
    ];
    let thresholds = GovernanceThresholds {
        min_samples: 3,
        min_win_rate: 0.60,
        min_expectancy_r: 0.10,
        max_losing_streak: 2,
        demote_after_failures: 2,
    };

    let report = build_ops_report(OpsReportInput {
        outcomes,
        slo_summaries: slo,
        thresholds,
    });
    let output = format_ops_report(&report);

    assert!(output.contains("运行日报"));
    assert!(output.contains("R2S-HQ"));
    assert!(output.contains("win=66.7%"));
    assert!(output.contains("price"));
    assert!(output.contains("availability=100.0%"));
    assert!(output.contains("liquidity"));
    assert!(output.contains("availability=50.0%"));
    assert!(output.contains("Keep"));
}

#[test]
fn daily_report_flags_overdue_pending_paper_settlements() {
    let pending_path = std::env::temp_dir().join(format!(
        "daily_pending_{}_{}.json",
        std::process::id(),
        chrono::Utc::now().timestamp_nanos_opt().unwrap_or_default()
    ));
    std::fs::write(
        &pending_path,
        r#"
        [
          {"alpha_label":"R2S-HQ","settle_due_ts":"2026-07-03T09:40:00Z"},
          {"alpha_label":"R2S-ST-FAR","settle_due_ts":"2026-07-03T10:02:00Z"}
        ]
        "#,
    )
    .expect("write pending settlements");

    let summary = PendingSettlementSummary::from_pending_file(
        &pending_path,
        chrono::DateTime::parse_from_rfc3339("2026-07-03T10:00:00Z")
            .unwrap()
            .with_timezone(&chrono::Utc),
        15,
    )
    .expect("pending summary");

    assert_eq!(summary.pending_count, 2);
    assert_eq!(summary.overdue_count, 1);
    assert_eq!(summary.oldest_due_age_minutes, Some(20));
    assert_eq!(summary.oldest_alpha_label.as_deref(), Some("R2S-HQ"));

    let _ = std::fs::remove_file(pending_path);
}

#[test]
fn daily_report_combines_ops_slo_pending_and_writes_json_artifact() {
    let output_path = std::env::temp_dir().join(format!(
        "daily_report_{}_{}.json",
        std::process::id(),
        chrono::Utc::now().timestamp_nanos_opt().unwrap_or_default()
    ));
    let outcomes = vec![
        StrategyOutcome::new("R2S-HQ", 0.8, 0.0, 0.0),
        StrategyOutcome::new("R2S-HQ", -1.0, 0.0, 0.0),
        StrategyOutcome::new("R2S-HQ", 0.8, 0.0, 0.0),
    ];
    let slo = vec![summarize_feed_slo(
        "price",
        &[FeedObservation::ok(120), FeedObservation::ok(180)],
    )];
    let thresholds = GovernanceThresholds {
        min_samples: 3,
        min_win_rate: 0.60,
        min_expectancy_r: 0.05,
        max_losing_streak: 2,
        demote_after_failures: 2,
    };
    let pending_summary = PendingSettlementSummary {
        pending_path: "logs/alpha_paper_settlements.csv.pending.json".to_string(),
        pending_count: 1,
        overdue_count: 0,
        oldest_due_age_minutes: Some(5),
        oldest_alpha_label: Some("R2S-HQ".to_string()),
    };

    let report = build_daily_report(DailyReportInput {
        generated_at: chrono::DateTime::parse_from_rfc3339("2026-07-03T10:00:00Z")
            .unwrap()
            .with_timezone(&chrono::Utc),
        outcomes,
        slo_summaries: slo,
        thresholds,
        pending_summary,
        settlement_health: SettlementHealth {
            pending: 3,
            overdue: 1,
            retryable_error: 2,
            quarantined: 1,
            unacknowledged: Some(4),
            statistics_status: "indexed".into(),
            degraded: true,
        },
        slo_latency_warn_ms: 2_000,
        slo_availability_warn: 0.995,
    });

    assert_eq!(report.ops.rules.len(), 1);
    assert_eq!(report.pending_settlements.pending_count, 1);
    assert!(
        report
            .health_notes
            .iter()
            .any(|note| note.contains("pending=1"))
    );

    write_daily_report_json(&report, &output_path).expect("write daily report");
    let raw = std::fs::read_to_string(&output_path).expect("read daily report");
    assert!(raw.contains("\"pending_count\": 1"));
    assert!(raw.contains("\"feed\": \"price\""));
    assert!(raw.contains("\"retryable_error\": 2"));
    assert!(report.health_notes.iter().any(|note| {
        note == "pending=3 overdue=1 retry=2 quarantined=1 unacked=4 stats=indexed degraded=true"
    }));
    assert!(
        report
            .health_notes
            .iter()
            .any(|note| note == "legacy_pending=1")
    );

    let _ = std::fs::remove_file(output_path);
}
