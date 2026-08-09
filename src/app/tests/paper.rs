use super::helpers::*;
use crate::app::paper_csv::alpha_paper_settlement_fields;
use crate::app::paper_settlement::{
    AlphaPaperSettlementAdapter, materialize_alpha_paper_row, resolve_alpha_paper_payload,
    task_draft,
};
use crate::{
    alpha::{AlphaCandidate, AlphaExpectancyGrade, AlphaRuleId, aligned_window_start_ms},
    config::{SettlementLane, SettlementLaneMode},
    liquidity::domain::types::{PriceVolumeRelation, TradeFlowSummary, TradeWindowFlow},
    settlement::{SettlementAdapter, SettlementEvidence, SettlementId, StoredSettlementResult},
    types::CvdTrend,
};

fn paper_evidence(
    signal_id: &str,
    signal_ts_ms: i64,
    target_ts_ms: i64,
    price: f64,
    actual_ts_ms: i64,
    timely: bool,
) -> SettlementEvidence {
    let horizon_ms = target_ts_ms.saturating_sub(signal_ts_ms).max(3);
    SettlementEvidence {
        settlement_id: SettlementId::new(SettlementLane::AlphaPaper, signal_id).unwrap(),
        aggregate_trade_id: 99,
        source: "AggTradeLast".into(),
        target_ts_ms,
        actual_ts_ms,
        price,
        lag_ms: actual_ts_ms.saturating_sub(target_ts_ms),
        timely,
        aggressive_buy: None,
        high_price: Some(64_100.0),
        high_ts_ms: Some(signal_ts_ms + horizon_ms / 3),
        low_price: Some(63_900.0),
        low_ts_ms: Some(signal_ts_ms + horizon_ms * 2 / 3),
    }
}

fn matched_paper_candidate(rule_id: AlphaRuleId, direction: MarketDirection) -> AlphaCandidate {
    AlphaCandidate {
        rule_id,
        rule_label: rule_id.label().to_string(),
        direction,
        matched: true,
        score: 88,
        expectancy_grade: AlphaExpectancyGrade::A,
        win_rate: 0.61,
        expectancy_r: 0.2,
        min_liquidity_score: 60,
        reasons: vec!["paper trigger test".to_string()],
        blockers: Vec::new(),
    }
}

fn long_confirming_snapshot(
    generated_at: chrono::DateTime<Utc>,
    price: f64,
) -> LiquidityApiSnapshotV1 {
    let mut snapshot = high_confidence_liquidity_snapshot_with_entry_at(price);
    snapshot.generated_at = generated_at;
    snapshot.snapshot.market_clock.emitted_at = generated_at;
    let trade_flow = TradeFlowSummary {
        price_change_10s_bps: Some(3.0),
        price_change_60s_bps: Some(8.0),
        realized_volatility_60s_bps: None,
        realized_volatility_180s_bps: None,
        realized_volatility_600s_bps: None,
        realized_volatility: Default::default(),
        window_10s: TradeWindowFlow {
            aggressive_buy_qty: 20.0,
            aggressive_sell_qty: 10.0,
            net_qty: 10.0,
        },
        window_60s: TradeWindowFlow {
            aggressive_buy_qty: 120.0,
            aggressive_sell_qty: 60.0,
            net_qty: 60.0,
        },
        cvd_delta_10s: 10.0,
        cvd_delta_60s: 60.0,
        cvd_trend: CvdTrend::Up,
        price_volume_relation: PriceVolumeRelation::Consistent,
        flow_windows: Vec::new(),
        flow_decay_score: 0.0,
        multi_window_flow_state: Default::default(),
    };
    for monitor in [
        snapshot.snapshot.monitor.as_mut(),
        snapshot.snapshot.liquidity_map.monitor.as_mut(),
    ]
    .into_iter()
    .flatten()
    {
        monitor.depth_pressure = DepthPressure::BuyStrengthening;
        monitor.trade_flow = Some(trade_flow.clone());
    }
    snapshot
}

#[test]
fn configured_paper_registration_keeps_all_simultaneous_valid_triggers() {
    let now = Utc::now();
    let mut app = test_app_with_live_window(live_window_at(100.0));
    app.live_window.liquidity_last_update = Some(now);
    app.config.alpha.live.clear();
    app.config.alpha.paper = vec![
        AlphaRuleId::R2lHqPbDeep.label().to_string(),
        AlphaRuleId::R2lPbDeep.label().to_string(),
    ];
    let mut decision = b_grade_decision();
    decision.ts = now.timestamp_millis();
    decision.liquidity_context = Some(long_confirming_snapshot(now, 100.0));
    decision.alpha_candidates = vec![
        matched_paper_candidate(AlphaRuleId::R2lHqPbDeep, MarketDirection::Long),
        matched_paper_candidate(AlphaRuleId::R2lPbDeep, MarketDirection::Long),
    ];
    app.observe_alpha_window_event(&mut decision);

    app.register_configured_alpha_paper_samples(&decision, DataHealth::Ready, &[]);

    assert_eq!(decision.alpha_triggered_now.len(), 2);
    assert_eq!(app.pending_alpha_paper_settlements.len(), 2);
    let labels = app
        .pending_alpha_paper_settlements
        .iter()
        .map(|sample| sample.alpha_label.as_str())
        .collect::<std::collections::BTreeSet<_>>();
    assert_eq!(
        labels,
        std::collections::BTreeSet::from([
            AlphaRuleId::R2lHqPbDeep.label(),
            AlphaRuleId::R2lPbDeep.label(),
        ])
    );
}

#[test]
fn paper_registration_uses_trigger_identity_and_aligned_window_end() {
    let now_ms = Utc::now().timestamp_millis();
    let signal_ts = aligned_window_start_ms(now_ms) + 279_000;
    let signal_time = Utc
        .timestamp_millis_opt(signal_ts)
        .single()
        .expect("valid signal time");
    let mut app = test_app_with_live_window(live_window_at(100.0));
    app.live_window.price_last_update = Utc::now();
    app.live_window.liquidity_last_update = Some(Utc::now());
    app.config.alpha.live.clear();
    app.config.alpha.paper = vec![AlphaRuleId::R2lHqPbDeep.label().to_string()];
    let mut decision = b_grade_decision();
    decision.ts = signal_ts;
    decision.liquidity_context = Some(long_confirming_snapshot(signal_time, 100.0));
    decision.alpha_candidates = vec![matched_paper_candidate(
        AlphaRuleId::R2lHqPbDeep,
        MarketDirection::Long,
    )];
    decision.alpha_decision = Some(test_alpha_decision(MarketDirection::Long, true, Vec::new()));
    app.observe_alpha_window_event(&mut decision);

    assert!(app.register_alpha_paper_sample(&decision));

    let sample = &app.pending_alpha_paper_settlements[0];
    let trigger = &decision.alpha_triggered_now[0];
    assert_eq!(sample.signal_id, trigger.trigger_id);
    assert_eq!(sample.signal_ts, signal_ts);
    assert_eq!(
        sample.settle_due_ts,
        aligned_window_start_ms(signal_ts) + 600_000
    );
}

#[test]
fn alpha_paper_outcome_uses_ten_minute_event_direction() {
    let long_win = alpha_paper_outcome(MarketDirection::Long, 100.0, 101.0);
    assert_eq!(long_win.label, "WIN");
    assert!(long_win.win);
    assert!((long_win.return_bps - 100.0).abs() < 1e-9);

    let short_win = alpha_paper_outcome(MarketDirection::Short, 100.0, 99.0);
    assert_eq!(short_win.label, "WIN");
    assert!(short_win.win);
    assert!((short_win.return_bps - 100.0).abs() < 1e-9);

    let long_loss = alpha_paper_outcome(MarketDirection::Long, 100.0, 99.0);
    assert_eq!(long_loss.label, "LOSS");
    assert!(!long_loss.win);
    assert!((long_loss.return_bps + 100.0).abs() < 1e-9);
}

#[test]
fn paper_kernel_result_preserves_payoff_excursion_loss_and_cumulative_fields() {
    let now = Utc::now();
    let mut app = test_app_with_live_window(LiveWindowState {
        window_open: 64_000.0,
        current_price: 64_000.0,
        window_ret: 0.0,
        window_cross_count: 0,
        minute_in_window: 2,
        last_update: now,
        price_last_update: now,
        price_source: CurrentPriceSource::AggTradeLast,
        liquidity_last_update: Some(now),
    });
    let mut decision = b_grade_decision();
    decision.alpha_decision = Some(test_alpha_decision(
        MarketDirection::Short,
        true,
        Vec::new(),
    ));
    decision.features.kline_structure.position_in_range = Some(0.40);
    assert!(app.register_alpha_paper_sample(&decision));
    let sample = app.pending_alpha_paper_settlements[0].clone();
    let evidence = paper_evidence(
        &sample.signal_id,
        sample.signal_ts,
        sample.settle_due_ts,
        63_950.0,
        sample.settle_due_ts + 500,
        true,
    );

    let resolved = resolve_alpha_paper_payload(&sample, &evidence, 5_000).unwrap();
    let row = materialize_alpha_paper_row(&resolved, 9, 18);

    assert_eq!(row.outcome, "WIN");
    assert_eq!(row.event_result_r, Some(0.8));
    assert_eq!(row.win, Some(true));
    assert!((row.mfe_bps - 15.625).abs() < 1e-9);
    assert!((row.mae_bps + 15.625).abs() < 1e-9);
    let horizon_ms = sample.settle_due_ts - sample.signal_ts;
    assert_eq!(row.time_to_mfe_sec, Some((horizon_ms * 2 / 3) / 1_000));
    assert_eq!(row.time_to_mae_sec, Some((horizon_ms / 3) / 1_000));
    assert_eq!(row.cumulative_samples, 19);
    assert_eq!(row.cumulative_wins, 10);
    assert_eq!(row.cumulative_win_rate, 10.0 / 19.0);
    assert_eq!(
        resolved.compatibility.settlement_id,
        SettlementId::new(SettlementLane::AlphaPaper, &sample.signal_id).unwrap()
    );
    let draft = task_draft(&sample, 5_000).unwrap();
    assert_eq!(draft.trace_id, format!("alpha-paper:{}", sample.signal_id));

    let flat = resolve_alpha_paper_payload(
        &sample,
        &paper_evidence(
            &sample.signal_id,
            sample.signal_ts,
            sample.settle_due_ts,
            sample.entry_price,
            sample.settle_due_ts + 500,
            true,
        ),
        5_000,
    )
    .unwrap();
    assert_eq!(flat.row.outcome, "FLAT");
    assert_eq!(flat.row.event_result_r, Some(-1.0));
    assert_eq!(flat.row.win, Some(false));
}

#[test]
fn paper_kernel_late_result_is_invalid_and_does_not_increment_totals() {
    let now = Utc::now();
    let mut app = test_app_with_live_window(live_window_at(64_000.0));
    app.live_window.price_last_update = now;
    app.live_window.liquidity_last_update = Some(now);
    let mut decision = b_grade_decision();
    decision.alpha_decision = Some(test_alpha_decision(MarketDirection::Long, true, Vec::new()));
    assert!(app.register_alpha_paper_sample(&decision));
    let sample = app.pending_alpha_paper_settlements[0].clone();
    let evidence = paper_evidence(
        &sample.signal_id,
        sample.signal_ts,
        sample.settle_due_ts,
        64_100.0,
        sample.settle_due_ts + 6_000,
        false,
    );

    let resolved = resolve_alpha_paper_payload(&sample, &evidence, 5_000).unwrap();
    let row = materialize_alpha_paper_row(&resolved, 9, 18);

    assert_eq!(row.outcome, "INVALID_LATE");
    assert_eq!(row.event_result_r, None);
    assert_eq!(row.win, None);
    assert_eq!(row.loss_category, "settlement_late");
    assert_eq!(row.cumulative_samples, 18);
    assert_eq!(row.cumulative_wins, 9);
}

#[test]
fn paper_kernel_delivery_is_shadow_safe_retryable_and_restart_idempotent() {
    let now = Utc::now();
    let mut app = test_app_with_live_window(live_window_at(64_000.0));
    app.live_window.price_last_update = now;
    app.live_window.liquidity_last_update = Some(now);
    let mut decision = b_grade_decision();
    decision.alpha_decision = Some(test_alpha_decision(
        MarketDirection::Short,
        true,
        Vec::new(),
    ));
    assert!(app.register_alpha_paper_sample(&decision));
    let sample = app.pending_alpha_paper_settlements[0].clone();
    let resolved = resolve_alpha_paper_payload(
        &sample,
        &paper_evidence(
            &sample.signal_id,
            sample.signal_ts,
            sample.settle_due_ts,
            63_950.0,
            sample.settle_due_ts + 500,
            true,
        ),
        5_000,
    )
    .unwrap();
    let stored = StoredSettlementResult {
        settlement_id: resolved.compatibility.settlement_id.clone(),
        result_version: "alpha_paper_result.v1".into(),
        result_json: serde_json::to_value(&resolved).unwrap(),
        created_at_ms: sample.settle_due_ts + 500,
        acknowledged_at_ms: None,
    };
    let root = std::env::temp_dir().join(format!(
        "paper-kernel-delivery-{}-{}",
        std::process::id(),
        now.timestamp_nanos_opt().unwrap_or_default()
    ));
    std::fs::create_dir_all(&root).unwrap();
    let mut config = isolated_test_config("paper_kernel_delivery");
    config.alert.alpha_paper_settlement_csv_path = root.join("paper.csv").display().to_string();
    config.slo.artifacts_dir = root.join("slo").display().to_string();

    let mut shadow = AlphaPaperSettlementAdapter::new(&config, SettlementLaneMode::Shadow);
    assert!(shadow.deliver(&stored).unwrap().notification.is_none());
    assert!(!std::path::Path::new(&config.alert.alpha_paper_settlement_csv_path).exists());

    let invalid_path = root.join("invalid-output");
    std::fs::create_dir_all(&invalid_path).unwrap();
    let mut invalid_config = config.clone();
    invalid_config.alert.alpha_paper_settlement_csv_path = invalid_path.display().to_string();
    let mut failing = AlphaPaperSettlementAdapter::new(&invalid_config, SettlementLaneMode::Kernel);
    assert!(failing.deliver(&stored).is_err());

    let mut first = AlphaPaperSettlementAdapter::new(&config, SettlementLaneMode::Kernel);
    let first_receipt = first.deliver(&stored).unwrap();
    assert!(!first_receipt.already_present);
    assert_eq!(
        first_receipt.notification.unwrap(),
        format_alpha_paper_terminal_settlement(
            &resolved.row.alpha,
            &resolved.row.direction,
            "WIN",
            resolved.row.entry_price,
            resolved.row.settle_price,
            resolved.row.return_bps,
            resolved.row.mfe_bps,
            resolved.row.mae_bps,
            &resolved.row.loss_category,
            1,
            1,
            1.0,
            &resolved.row.settle_time,
        )
    );
    let mut restarted = AlphaPaperSettlementAdapter::new(&config, SettlementLaneMode::Kernel);
    assert!(restarted.deliver(&stored).unwrap().already_present);
    let mut second_sample = sample.clone();
    second_sample.signal_id = format!("{}:restart-next", sample.signal_id);
    let second_resolved = resolve_alpha_paper_payload(
        &second_sample,
        &paper_evidence(
            &second_sample.signal_id,
            second_sample.signal_ts,
            second_sample.settle_due_ts,
            63_900.0,
            second_sample.settle_due_ts + 500,
            true,
        ),
        5_000,
    )
    .unwrap();
    let second_stored = StoredSettlementResult {
        settlement_id: second_resolved.compatibility.settlement_id.clone(),
        result_version: "alpha_paper_result.v1".into(),
        result_json: serde_json::to_value(&second_resolved).unwrap(),
        created_at_ms: second_sample.settle_due_ts + 500,
        acknowledged_at_ms: None,
    };
    assert!(!restarted.deliver(&second_stored).unwrap().already_present);
    let contents = std::fs::read_to_string(&config.alert.alpha_paper_settlement_csv_path).unwrap();
    let last_fields = crate::storage::csv::parse_line(contents.lines().last().unwrap());
    assert_eq!(
        &last_fields[last_fields.len() - 3..],
        &["2".to_string(), "2".to_string(), "1.000000".to_string()]
    );
    assert_eq!(contents.lines().count(), 3);
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn paper_lane_modes_register_durable_tasks_without_kernel_pending_json() {
    for mode in [SettlementLaneMode::Shadow, SettlementLaneMode::Kernel] {
        let now = Utc::now();
        let mut app = test_app_with_live_window(live_window_at(64_000.0));
        app.live_window.price_last_update = now;
        app.live_window.liquidity_last_update = Some(now);
        app.config.settlement.lanes.alpha_paper = mode;
        let pending_path = pending_alpha_paper_settlements_path(&app.config);
        let _ = std::fs::remove_file(&pending_path);
        let mut decision = b_grade_decision();
        decision.alpha_decision = Some(test_alpha_decision(
            MarketDirection::Short,
            true,
            Vec::new(),
        ));

        assert!(app.register_alpha_paper_sample(&decision));
        let sample = if mode == SettlementLaneMode::Kernel {
            assert!(app.pending_alpha_paper_settlements.is_empty());
            assert_eq!(app.alpha_paper_kernel_registrations.len(), 1);
            assert!(!pending_path.exists());
            &app.alpha_paper_kernel_registrations[0]
        } else {
            assert_eq!(app.pending_alpha_paper_settlements.len(), 1);
            assert!(pending_path.exists());
            &app.pending_alpha_paper_settlements[0]
        };
        let settlement_id =
            SettlementId::new(SettlementLane::AlphaPaper, &sample.signal_id).unwrap();
        assert!(
            app.settlement_kernel
                .task(&settlement_id)
                .unwrap()
                .is_some()
        );
        let _ = std::fs::remove_file(pending_path);
    }
}

#[test]
fn append_alpha_paper_settlement_csv_writes_header_and_cumulative_stats() {
    let path = std::env::temp_dir().join(format!(
        "alpha_paper_settlements_{}_{}.csv",
        std::process::id(),
        Utc::now().timestamp_nanos_opt().unwrap_or_default()
    ));
    let row = AlphaPaperSettlementCsvRow {
        signal_id: "signal-1".to_string(),
        settlement_price_protocol: crate::event_contract::SETTLEMENT_PRICE_PROTOCOL.to_string(),
        signal_time: "10:00:00".to_string(),
        settle_time: "10:10:00".to_string(),
        target_settle_time: "10:10:00".to_string(),
        settlement_lag_ms: 0,
        timely: true,
        alpha: "R2S-HQ".to_string(),
        direction: "偏空".to_string(),
        grade: "A".to_string(),
        score: 88,
        entry_price_source: "AggTradeLast".to_string(),
        settle_price_source: "AggTradeLast".to_string(),
        entry_price: 100.0,
        settle_price: 99.0,
        best_price: 98.8,
        worst_price: 100.4,
        return_bps: 100.0,
        mfe_bps: 120.0,
        mae_bps: -40.0,
        time_to_mfe_sec: Some(120),
        time_to_mae_sec: Some(30),
        outcome: "WIN".to_string(),
        event_result_r: Some(0.8),
        win: Some(true),
        loss_category: "-".to_string(),
        market_regime_label: "向下破位".to_string(),
        market_regime_confidence: 82,
        market_regime_direction: "偏空".to_string(),
        scan_minute: 3,
        expectancy_r: 0.24,
        win_rate_at_signal: 0.69,
        expectancy_source: crate::alpha::metadata::REFERENCE_EXPECTANCY_SOURCE.to_string(),
        kline_time: "10:00:00".to_string(),
        liquidity_time: "10:00:00".to_string(),
        liquidity_age_ms_at_signal: Some(120),
        period: "10m".to_string(),
        period_start_time: "10:00:00".to_string(),
        period_end_time: "10:10:00".to_string(),
        entry_reason: "R2S-HQ;35K structure bias short;CVD down".to_string(),
        decision_reasons: "35K structure bias short | fakeout rate is high".to_string(),
        signal_reasons: "short pullback confirmed".to_string(),
        alpha_blockers: "supportive wall confirmation missing".to_string(),
        liquidity_confirmed: false,
        liquidity_blockers: "supportive wall confirmation missing".to_string(),
        data_health: "Ready".to_string(),
        kline_structure: "Short:ShortContinuation".to_string(),
        kline_quality_score: 60,
        kline_position_in_range: Some(-0.24),
        supertrend_1m: "Short".to_string(),
        supertrend_5m: "Short".to_string(),
        pullback_summary: "ema_stack=Short depth=35.50 touchEMA25=true touchST=true reclaimEMA7=false confirmBars=1".to_string(),
        liquidity_summary: "conf=High exec=true cvd=Down depth=SellStrengthening".to_string(),
        feature_snapshot_json: "{\"fakeout_rate\":0.5}".to_string(),
        alpha_candidates_json: "[{\"rule_label\":\"R2S-HQ\"}]".to_string(),
        liquidity_snapshot_json: "{\"generated_at\":\"2026-06-18T10:00:00Z\"}".to_string(),
        cumulative_samples: 1,
        cumulative_wins: 1,
        cumulative_win_rate: 1.0,
    };

    append_alpha_paper_settlement_csv(path.clone(), &row).expect("append csv");
    let contents = fs::read_to_string(&path).expect("read csv");
    let _ = fs::remove_file(&path);

    assert!(
        contents
            .contains("signal_id,settlement_price_protocol,signal_time,settle_time,target_settle_time,settlement_lag_ms,timely,alpha")
    );
    for column in [
        "best_price",
        "worst_price",
        "mfe_bps",
        "mae_bps",
        "time_to_mfe_sec",
        "time_to_mae_sec",
        "loss_category",
        "market_regime_label",
        "market_regime_confidence",
        "market_regime_direction",
        "event_result_r",
        "expectancy_source",
    ] {
        assert!(contents.contains(column), "missing csv column {column}");
    }
    assert!(contents.contains("period,period_start_time,period_end_time"));
    assert!(contents.contains("entry_reason,decision_reasons,signal_reasons"));
    assert!(
        contents.contains("feature_snapshot_json,alpha_candidates_json,liquidity_snapshot_json")
    );
    assert!(contents.contains("R2S-HQ,偏空,A,88"));
    assert!(contents.contains(crate::alpha::metadata::REFERENCE_EXPECTANCY_SOURCE));
    assert!(contents.contains("R2S-HQ;35K structure bias short;CVD down"));
    assert!(contents.contains("10m,10:00:00,10:10:00"));
    assert!(contents.contains(",1,1,1.000000"));
}

#[test]
fn append_alpha_paper_settlement_csv_rotates_incompatible_legacy_header() {
    let path = std::env::temp_dir().join(format!(
        "alpha_paper_legacy_{}_{}.csv",
        std::process::id(),
        Utc::now().timestamp_nanos_opt().unwrap_or_default()
    ));
    fs::write(&path, "old_header\nold_value\n").expect("write legacy csv");
    let row = AlphaPaperSettlementCsvRow {
        signal_id: "signal-legacy".to_string(),
        settlement_price_protocol: crate::event_contract::SETTLEMENT_PRICE_PROTOCOL.to_string(),
        signal_time: "10:00:00".to_string(),
        settle_time: "10:10:00".to_string(),
        target_settle_time: "10:10:00".to_string(),
        settlement_lag_ms: 0,
        timely: true,
        alpha: "R2S-HQ".to_string(),
        direction: "偏空".to_string(),
        grade: "A".to_string(),
        score: 88,
        entry_price_source: "AggTradeLast".to_string(),
        settle_price_source: "AggTradeLast".to_string(),
        entry_price: 100.0,
        settle_price: 99.0,
        best_price: 98.8,
        worst_price: 100.4,
        return_bps: 100.0,
        mfe_bps: 120.0,
        mae_bps: -40.0,
        time_to_mfe_sec: Some(120),
        time_to_mae_sec: Some(30),
        outcome: "WIN".to_string(),
        event_result_r: Some(0.8),
        win: Some(true),
        loss_category: "-".to_string(),
        market_regime_label: "向下破位".to_string(),
        market_regime_confidence: 82,
        market_regime_direction: "偏空".to_string(),
        scan_minute: 3,
        expectancy_r: 0.24,
        win_rate_at_signal: 0.69,
        expectancy_source: crate::alpha::metadata::REFERENCE_EXPECTANCY_SOURCE.to_string(),
        kline_time: "10:00:00".to_string(),
        liquidity_time: "10:00:00".to_string(),
        liquidity_age_ms_at_signal: Some(120),
        period: "10m".to_string(),
        period_start_time: "10:00:00".to_string(),
        period_end_time: "10:10:00".to_string(),
        entry_reason: "reason".to_string(),
        decision_reasons: "decision".to_string(),
        signal_reasons: "signal".to_string(),
        alpha_blockers: "-".to_string(),
        liquidity_confirmed: true,
        liquidity_blockers: "-".to_string(),
        data_health: "Ready".to_string(),
        kline_structure: "Short:ShortContinuation".to_string(),
        kline_quality_score: 60,
        kline_position_in_range: Some(-0.24),
        supertrend_1m: "Short".to_string(),
        supertrend_5m: "Short".to_string(),
        pullback_summary: "pullback".to_string(),
        liquidity_summary: "liquidity".to_string(),
        feature_snapshot_json: "{}".to_string(),
        alpha_candidates_json: "[]".to_string(),
        liquidity_snapshot_json: "{}".to_string(),
        cumulative_samples: 1,
        cumulative_wins: 1,
        cumulative_win_rate: 1.0,
    };

    append_alpha_paper_settlement_csv(path.clone(), &row).expect("append csv");
    let contents = fs::read_to_string(&path).expect("read csv");
    let _ = fs::remove_file(&path);

    assert!(
        contents.starts_with(
            "signal_id,settlement_price_protocol,signal_time,settle_time,target_settle_time,settlement_lag_ms,timely,alpha"
        )
    );
    assert!(!contents.contains("old_header"));
}

#[test]
fn alpha_registration_freshness_blocks_stale_price_or_liquidity() {
    let now = Utc::now();
    let fresh = LiveWindowState {
        window_open: 62_000.0,
        current_price: 62_100.0,
        window_ret: 0.0,
        window_cross_count: 0,
        minute_in_window: 2,
        last_update: now - chrono::Duration::seconds(30),
        price_last_update: now,
        price_source: CurrentPriceSource::AggTradeLast,
        liquidity_last_update: Some(now),
    };
    assert!(alpha_registration_freshness_blockers(&fresh).is_empty());

    let stale_price = LiveWindowState {
        price_last_update: now - chrono::Duration::seconds(3),
        ..fresh.clone()
    };
    assert!(
        alpha_registration_freshness_blockers(&stale_price)
            .iter()
            .any(|reason| reason.contains("价格age="))
    );

    let stale_liquidity = LiveWindowState {
        liquidity_last_update: Some(now - chrono::Duration::seconds(3)),
        ..fresh
    };
    assert!(
        alpha_registration_freshness_blockers(&stale_liquidity)
            .iter()
            .any(|reason| reason.contains("盘口age="))
    );
}

#[test]
fn alpha_paper_registration_requires_confirmed_liquidity_without_legacy_35k_hard_gate() {
    let now = Utc::now();
    let mut live_window = LiveWindowState {
        window_open: 62_000.0,
        current_price: 62_100.0,
        window_ret: 0.0,
        window_cross_count: 0,
        minute_in_window: 2,
        last_update: now,
        price_last_update: now,
        price_source: CurrentPriceSource::AggTradeLast,
        liquidity_last_update: Some(now),
    };
    let mut decision = b_grade_decision();
    decision.features.kline_structure.position_in_range = Some(1.20);
    decision.alpha_decision = Some(test_alpha_decision(MarketDirection::Long, true, Vec::new()));

    let blockers = alpha_paper_registration_blockers(&decision, &live_window);
    assert!(
        blockers.is_empty(),
        "35K position is a feature/risk input now, not a paper registration hard gate"
    );

    decision.features.kline_structure.position_in_range = Some(0.55);
    decision.alpha_decision = Some(test_alpha_decision(
        MarketDirection::Long,
        false,
        vec!["CVD is counter to long alpha".to_string()],
    ));
    live_window.liquidity_last_update = Some(now);

    let blockers = alpha_paper_registration_blockers(&decision, &live_window);
    assert!(
        blockers
            .iter()
            .any(|reason| reason.contains("盘口确认未通过"))
    );

    decision.alpha_decision = Some(test_alpha_decision(MarketDirection::Long, true, Vec::new()));

    assert!(alpha_paper_registration_blockers(&decision, &live_window).is_empty());

    let alpha = decision.alpha_decision.as_mut().expect("alpha decision");
    alpha.signal.expectancy_grade = crate::alpha::AlphaExpectancyGrade::B;
    let blockers = alpha_paper_registration_blockers(&decision, &live_window);
    assert!(
        blockers
            .iter()
            .any(|reason| reason.contains("纸面登记仅接受A/S"))
    );

    let alpha = decision.alpha_decision.as_mut().expect("alpha decision");
    alpha.signal.rule_id = crate::alpha::AlphaRuleId::MsrRevLong;
    alpha.signal.rule_label = crate::alpha::AlphaRuleId::MsrRevLong.label().to_string();
    alpha.signal.expectancy_grade = crate::alpha::AlphaExpectancyGrade::C;
    assert!(
        alpha_paper_registration_blockers(&decision, &live_window).is_empty(),
        "MSR-REV-LONG keeps its honest research prior while collecting paper outcomes"
    );
}

#[test]
fn alpha_paper_registration_deduplicates_same_window_but_allows_next_window() {
    let now = Utc::now();
    let window_start_ms = aligned_window_start_ms(now.timestamp_millis());
    let live_window = LiveWindowState {
        window_open: 64_000.0,
        current_price: 64_000.0,
        window_ret: 0.0,
        window_cross_count: 0,
        minute_in_window: 2,
        last_update: now,
        price_last_update: now,
        price_source: CurrentPriceSource::AggTradeLast,
        liquidity_last_update: Some(now),
    };
    let mut app = test_app_with_live_window(live_window);
    app.config.alpha.live = vec![AlphaRuleId::R2sHq.label().to_string()];
    let mut decision = b_grade_decision();
    decision.alpha_decision = Some(test_alpha_decision(
        MarketDirection::Short,
        true,
        Vec::new(),
    ));
    decision.ts = window_start_ms + 120_000;
    decision.alpha_candidates = vec![matched_paper_candidate(
        AlphaRuleId::R2sHq,
        MarketDirection::Short,
    )];
    decision.features.kline_structure.position_in_range = Some(0.40);
    app.observe_alpha_window_event(&mut decision);

    assert!(app.register_alpha_paper_sample(&decision));

    app.live_window.current_price = 63_920.0;
    app.live_window.price_last_update = Utc::now();
    app.live_window.liquidity_last_update = Some(Utc::now());
    assert!(!app.register_alpha_paper_sample(&decision));

    assert_eq!(app.pending_alpha_paper_settlements.len(), 1);
    assert_eq!(app.pending_alpha_paper_settlements[0].entry_price, 64_000.0);

    let mut next_window = decision.clone();
    next_window.ts = window_start_ms + 600_000;
    next_window.alpha_window_event = None;
    next_window.alpha_triggered_now.clear();
    app.observe_alpha_window_event(&mut next_window);

    assert_eq!(next_window.alpha_triggered_now.len(), 1);
    let blockers = alpha_paper_registration_blockers(&next_window, &app.live_window);
    assert!(blockers.is_empty(), "{blockers:?}");
    assert!(
        app.register_alpha_paper_sample(&next_window),
        "next trigger id={}",
        next_window.alpha_triggered_now[0].trigger_id
    );
    assert_eq!(app.pending_alpha_paper_settlements.len(), 2);
    assert_ne!(
        app.pending_alpha_paper_settlements[0].signal_id,
        app.pending_alpha_paper_settlements[1].signal_id
    );
}

#[test]
fn alpha_paper_registration_waits_for_startup_liquidity_warmup() {
    let now = Utc::now();
    let live_window = LiveWindowState {
        window_open: 64_000.0,
        current_price: 64_000.0,
        window_ret: 0.0,
        window_cross_count: 0,
        minute_in_window: 2,
        last_update: now,
        price_last_update: now,
        price_source: CurrentPriceSource::AggTradeLast,
        liquidity_last_update: Some(now),
    };
    let mut app = test_app_with_live_window(live_window);
    app.config.alpha.registration_warmup_secs = 60;
    let mut decision = b_grade_decision();
    decision.alpha_decision = Some(test_alpha_decision(
        MarketDirection::Short,
        true,
        Vec::new(),
    ));
    decision.features.kline_structure.position_in_range = Some(0.40);

    app.alpha_registration_ready_since = None;
    assert!(!app.register_alpha_paper_sample(&decision));

    app.alpha_registration_ready_since = Some(now - chrono::Duration::seconds(59));
    assert!(!app.register_alpha_paper_sample(&decision));

    app.alpha_registration_ready_since = Some(now - chrono::Duration::seconds(60));
    assert!(app.register_alpha_paper_sample(&decision));
    assert_eq!(app.pending_alpha_paper_settlements.len(), 1);
}

#[test]
fn alpha_paper_pending_settlements_survive_restart_until_due_settlement() {
    let now = Utc::now();
    let live_window = LiveWindowState {
        window_open: 64_000.0,
        current_price: 64_000.0,
        window_ret: 0.0,
        window_cross_count: 0,
        minute_in_window: 2,
        last_update: now,
        price_last_update: now,
        price_source: CurrentPriceSource::AggTradeLast,
        liquidity_last_update: Some(now),
    };
    let mut app = test_app_with_live_window(live_window);
    app.config.alpha.restore_pending_on_startup = true;
    let path = std::env::temp_dir().join(format!(
        "alpha_paper_restart_{}_{}.csv",
        std::process::id(),
        now.timestamp_nanos_opt().unwrap_or_default()
    ));
    app.config.alert.alpha_paper_settlement_csv_path = path.to_string_lossy().to_string();
    let pending_path = pending_alpha_paper_settlements_path(&app.config);
    let _ = std::fs::remove_file(&pending_path);
    let _ = std::fs::remove_file(&path);

    let mut decision = b_grade_decision();
    decision.alpha_decision = Some(test_alpha_decision(
        MarketDirection::Short,
        true,
        Vec::new(),
    ));
    decision.features.kline_structure.position_in_range = Some(0.40);

    assert!(app.register_alpha_paper_sample(&decision));
    assert!(pending_path.exists());
    let restored = load_pending_alpha_paper_settlements(&app.config);
    assert_eq!(restored.len(), 1);
    assert_eq!(restored[0].entry_price, 64_000.0);

    let mut restarted_app = test_app_with_live_window(app.live_window.clone());
    restarted_app.config.alert.alpha_paper_settlement_csv_path = path.to_string_lossy().to_string();
    restarted_app.pending_alpha_paper_settlements = restored;
    restarted_app.live_window.current_price = 63_900.0;
    restarted_app.live_window.price_last_update = Utc
        .timestamp_millis_opt(restarted_app.pending_alpha_paper_settlements[0].settle_due_ts + 500)
        .single()
        .expect("valid settlement timestamp");
    restarted_app
        .settle_due_alpha_paper_samples()
        .expect("settle pending paper sample after restart");

    assert!(
        std::fs::read_to_string(&path)
            .expect("settlement csv")
            .contains("WIN")
    );
    assert!(!pending_path.exists());

    let _ = std::fs::remove_file(path);
}

#[test]
fn alpha_paper_pending_restore_can_be_disabled_and_quarantines_file() {
    let now = Utc::now();
    let live_window = LiveWindowState {
        window_open: 64_000.0,
        current_price: 64_000.0,
        window_ret: 0.0,
        window_cross_count: 0,
        minute_in_window: 2,
        last_update: now,
        price_last_update: now,
        price_source: CurrentPriceSource::AggTradeLast,
        liquidity_last_update: Some(now),
    };
    let mut app = test_app_with_live_window(live_window);
    let path = std::env::temp_dir().join(format!(
        "alpha_paper_no_restore_{}_{}.csv",
        std::process::id(),
        now.timestamp_nanos_opt().unwrap_or_default()
    ));
    app.config.alert.alpha_paper_settlement_csv_path = path.to_string_lossy().to_string();
    let pending_path = pending_alpha_paper_settlements_path(&app.config);
    let quarantined_path = disabled_pending_alpha_paper_settlements_path(&pending_path);
    let _ = std::fs::remove_file(&pending_path);
    let _ = std::fs::remove_file(&quarantined_path);

    let mut decision = b_grade_decision();
    decision.alpha_decision = Some(test_alpha_decision(
        MarketDirection::Short,
        true,
        Vec::new(),
    ));
    decision.features.kline_structure.position_in_range = Some(0.40);

    assert!(app.register_alpha_paper_sample(&decision));
    assert!(pending_path.exists());

    app.config.alpha.restore_pending_on_startup = false;
    let restored = load_pending_alpha_paper_settlements(&app.config);

    assert!(restored.is_empty());
    assert!(!pending_path.exists());
    assert!(quarantined_path.exists());

    let _ = std::fs::remove_file(path);
    let _ = std::fs::remove_file(quarantined_path);
}

#[test]
fn alpha_paper_settlement_records_mfe_mae_from_price_path() {
    let now = Utc::now();
    let live_window = LiveWindowState {
        window_open: 64_000.0,
        current_price: 64_000.0,
        window_ret: 0.0,
        window_cross_count: 0,
        minute_in_window: 2,
        last_update: now,
        price_last_update: now,
        price_source: CurrentPriceSource::AggTradeLast,
        liquidity_last_update: Some(now),
    };
    let mut app = test_app_with_live_window(live_window);
    let path = std::env::temp_dir().join(format!(
        "alpha_paper_excursion_{}_{}.csv",
        std::process::id(),
        now.timestamp_nanos_opt().unwrap_or_default()
    ));
    app.config.alert.alpha_paper_settlement_csv_path = path.to_string_lossy().to_string();
    let _ = std::fs::remove_file(&path);

    let mut decision = b_grade_decision();
    decision.alpha_decision = Some(test_alpha_decision(
        MarketDirection::Short,
        true,
        Vec::new(),
    ));
    decision.features.kline_structure.position_in_range = Some(0.40);

    assert!(app.register_alpha_paper_sample(&decision));
    let kernel_sample = app.pending_alpha_paper_settlements[0].clone();
    let horizon_ms = kernel_sample.settle_due_ts - kernel_sample.signal_ts;
    let favorable_ts = kernel_sample.signal_ts + horizon_ms / 3;
    let adverse_ts = kernel_sample.signal_ts + horizon_ms * 2 / 3;

    app.live_window.current_price = 63_900.0;
    app.live_window.price_last_update = Utc
        .timestamp_millis_opt(favorable_ts)
        .single()
        .expect("valid favorable timestamp");
    app.settle_due_alpha_paper_samples()
        .expect("update favorable excursion before due");

    app.live_window.current_price = 64_100.0;
    app.live_window.price_last_update = Utc
        .timestamp_millis_opt(adverse_ts)
        .single()
        .expect("valid adverse timestamp");
    app.settle_due_alpha_paper_samples()
        .expect("update adverse excursion before due");

    app.live_window.current_price = 63_950.0;
    app.live_window.price_last_update = Utc
        .timestamp_millis_opt(kernel_sample.settle_due_ts + 500)
        .single()
        .expect("valid settlement timestamp");
    app.settle_due_alpha_paper_samples()
        .expect("settle due paper sample");

    let contents = std::fs::read_to_string(&path).expect("settlement csv");
    let legacy_fields = crate::storage::csv::parse_line(contents.lines().nth(1).unwrap());
    let actual_ts_ms = kernel_sample.settle_due_ts + 500;
    let evidence = SettlementEvidence {
        settlement_id: SettlementId::new(SettlementLane::AlphaPaper, &kernel_sample.signal_id)
            .unwrap(),
        aggregate_trade_id: 100,
        source: format!("{:?}", CurrentPriceSource::AggTradeLast),
        target_ts_ms: kernel_sample.settle_due_ts,
        actual_ts_ms,
        price: 63_950.0,
        lag_ms: actual_ts_ms
            .saturating_sub(kernel_sample.settle_due_ts)
            .max(0),
        timely: true,
        aggressive_buy: None,
        high_price: Some(64_100.0),
        high_ts_ms: Some(adverse_ts),
        low_price: Some(63_900.0),
        low_ts_ms: Some(favorable_ts),
    };
    let resolved = resolve_alpha_paper_payload(
        &kernel_sample,
        &evidence,
        app.config.microstructure_samples.max_markout_lag_ms,
    )
    .unwrap();
    let kernel_row = materialize_alpha_paper_row(&resolved, 0, 0);
    assert_eq!(legacy_fields, alpha_paper_settlement_fields(&kernel_row));
    assert!(contents.contains(",63900.00,64100.00,"));
    assert!(contents.contains(",15.6250,-15.6250,"));
    assert!(contents.contains(&format!(
        ",{},{},",
        (favorable_ts - kernel_sample.signal_ts) / 1_000,
        (adverse_ts - kernel_sample.signal_ts) / 1_000
    )));
    assert!(contents.contains(",WIN,0.800000,true,"));
    assert!(
        !contents
            .lines()
            .next()
            .unwrap_or_default()
            .contains("mfe_r")
    );

    let _ = std::fs::remove_file(path);
}

#[test]
fn alpha_paper_late_settlement_is_audited_but_excluded_from_results() {
    let now = Utc::now();
    let live_window = LiveWindowState {
        window_open: 64_000.0,
        current_price: 64_000.0,
        window_ret: 0.0,
        window_cross_count: 0,
        minute_in_window: 2,
        last_update: now,
        price_last_update: now,
        price_source: CurrentPriceSource::AggTradeLast,
        liquidity_last_update: Some(now),
    };
    let mut app = test_app_with_live_window(live_window);
    app.config.microstructure_samples.max_markout_lag_ms = 5_000;
    let path = std::env::temp_dir().join(format!(
        "alpha_paper_late_{}_{}.csv",
        std::process::id(),
        now.timestamp_nanos_opt().unwrap_or_default()
    ));
    app.config.alert.alpha_paper_settlement_csv_path = path.to_string_lossy().to_string();
    let _ = std::fs::remove_file(&path);

    let mut decision = b_grade_decision();
    decision.alpha_decision = Some(test_alpha_decision(
        MarketDirection::Short,
        true,
        Vec::new(),
    ));
    decision.features.kline_structure.position_in_range = Some(0.40);
    assert!(app.register_alpha_paper_sample(&decision));

    app.live_window.current_price = 63_900.0;
    app.live_window.price_last_update =
        now + chrono::Duration::minutes(10) + chrono::Duration::seconds(6);
    app.settle_due_alpha_paper_samples()
        .expect("audit late paper settlement");

    let contents = std::fs::read_to_string(&path).expect("late settlement csv");
    assert!(contents.contains("settlement_lag_ms,timely"));
    assert!(contents.contains("INVALID_LATE"));
    assert_eq!(app.alpha_paper_settled, 0);
    assert_eq!(app.alpha_paper_wins, 0);
    assert!(app.pending_alpha_paper_settlements.is_empty());

    let _ = std::fs::remove_file(path);
}

#[test]
fn alpha_paper_terminal_settlement_shows_trade_details() {
    let text = format_alpha_paper_terminal_settlement(
        "R2S-HQ", "偏空", "WIN", 64_000.0, 63_900.0, 15.6, 20.0, -4.0, "-", 9, 18, 0.5, "08:26:44",
    );

    assert_eq!(
        text,
        "[结算WIN][纸盘] 08:26:44 | R2S-HQ 偏空 | WIN | 入场=64000.00 | 结算=63900.00 | 收益=+15.6bps | MFE=+20.0bps | MAE=-4.0bps | 累计=9/18 | 胜率=50.0%"
    );
    assert!(text.contains("R2S-HQ"));
    assert!(text.contains("入场=64000.00"));
    assert!(text.contains("结算=63900.00"));
    assert!(text.contains("收益=+15.6bps"));
    assert!(text.contains("MFE=+20.0bps"));
    assert!(text.contains("MAE=-4.0bps"));
}

#[test]
fn alpha_paper_terminal_settlement_marks_loss_and_flat_outcomes() {
    let loss = format_alpha_paper_terminal_settlement(
        "R2S-HQ",
        "偏空",
        "LOSS",
        64_000.0,
        64_100.0,
        -15.6,
        2.0,
        -20.0,
        "反抽",
        9,
        19,
        9.0 / 19.0,
        "08:36:44",
    );
    let flat = format_alpha_paper_terminal_settlement(
        "R2S-HQ", "偏空", "Flat", 64_000.0, 64_000.0, 0.0, 0.0, 0.0, "-", 9, 20, 0.45, "08:46:44",
    );

    assert!(loss.starts_with("[结算LOSS][纸盘]"));
    assert!(flat.starts_with("[观察结算][纸盘]"));
}

#[test]
fn pending_alpha_paper_restore_summary_explains_due_samples_after_restart() {
    let now = Utc::now();
    let live_window = LiveWindowState {
        window_open: 64_000.0,
        current_price: 64_000.0,
        window_ret: 0.0,
        window_cross_count: 0,
        minute_in_window: 2,
        last_update: now,
        price_last_update: now,
        price_source: CurrentPriceSource::AggTradeLast,
        liquidity_last_update: Some(now),
    };
    let mut app = test_app_with_live_window(live_window);
    let mut decision = b_grade_decision();
    decision.alpha_decision = Some(test_alpha_decision(
        MarketDirection::Short,
        true,
        Vec::new(),
    ));
    decision.features.kline_structure.position_in_range = Some(0.40);

    assert!(app.register_alpha_paper_sample(&decision));
    let text = format_pending_alpha_paper_restore_summary(
        &app.pending_alpha_paper_settlements,
        (now + chrono::Duration::minutes(11)).timestamp_millis(),
    )
    .expect("pending restore summary");

    assert!(text.contains("[纸面恢复]"));
    assert!(text.contains("待结算=1"));
    assert!(text.contains("已到期=1"));
    assert!(text.contains("补结算"));
}
