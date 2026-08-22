use super::helpers::*;

#[test]
fn low_grade_realtime_liquidity_does_not_generate_structure_position() {
    let config = Config::default();
    let mut decision = d_grade_decision();
    let live_window = live_window_at(63_577.0);
    let snapshot = liquidity_snapshot(
        63_577.0,
        DataConfidence::Medium,
        OrderBookStatus::Ready,
        false,
    );

    apply_liquidity_snapshot_to_decision(
        &config,
        &live_window,
        &mut decision,
        DataHealth::Ready,
        snapshot,
    );

    assert!(decision.market_structure_context.is_none());
    assert!(decision.liquidity_context.is_some());
    assert!(
        !decision
            .reasons
            .iter()
            .any(|reason| reason.contains("候选位置已生成"))
    );
    assert!(
        !decision
            .reasons
            .iter()
            .any(|reason| reason.contains("结构观察"))
    );

    let text = format_legacy_decision_cn_for_test(&decision);
    assert!(text.contains("结构阶段=等级不足，未进入结构判断"));
    assert!(text.contains("关键位点=仅A/B展示"));
    assert!(text.contains("执行=false"));
    assert!(!text.contains("未接入"));
    assert!(!text.contains("结构观察："));
    assert!(!text.contains("候选位置："));
    assert!(!text.contains("候选位置已生成"));
}

#[test]
fn low_confidence_liquidity_cannot_feed_strategy_structure() {
    assert!(!liquidity_snapshot_can_feed_strategy(
        DataConfidence::Low,
        OrderBookStatus::Ready,
        true,
        DataHealth::Ready,
    ));
    assert!(!liquidity_snapshot_can_feed_strategy(
        DataConfidence::High,
        OrderBookStatus::Stale,
        true,
        DataHealth::Ready,
    ));
    assert!(!liquidity_snapshot_can_feed_strategy(
        DataConfidence::High,
        OrderBookStatus::Ready,
        false,
        DataHealth::Ready,
    ));
    assert!(!liquidity_snapshot_can_feed_strategy(
        DataConfidence::Medium,
        OrderBookStatus::Ready,
        true,
        DataHealth::Ready,
    ));
}

#[test]
fn high_confidence_requires_high_data_execution_grade_and_all_feeds() {
    let config = Config::default();
    let high = high_confidence_liquidity_snapshot_with_entry();

    assert!(high_confidence_snapshot_can_feed_strategy(
        &config,
        &high,
        DataHealth::Ready
    ));

    let mut missing_book_ticker = high.clone();
    missing_book_ticker.snapshot.latency.book_ticker = None;
    assert!(!high_confidence_snapshot_can_feed_strategy(
        &config,
        &missing_book_ticker,
        DataHealth::Ready
    ));

    let mut medium = high;
    medium.snapshot.data_confidence = DataConfidence::Medium;
    assert!(!high_confidence_snapshot_can_feed_strategy(
        &config,
        &medium,
        DataHealth::Ready
    ));
}

#[test]
fn high_confidence_requires_each_feed_total_latency() {
    let config = Config::default();
    let mut snapshot = high_confidence_liquidity_snapshot_with_entry();
    snapshot
        .snapshot
        .latency
        .depth
        .as_mut()
        .expect("depth feed")
        .total_latency_ms = None;

    assert!(!high_confidence_snapshot_can_feed_strategy(
        &config,
        &snapshot,
        DataHealth::Ready
    ));

    let diagnostics = liquidity_readiness_diagnostics(
        &config,
        DataHealth::Ready,
        Duration::ZERO,
        1,
        Some(&snapshot),
        None,
    );

    assert!(diagnostics.missing_feeds.contains(&"depth".to_string()));
    assert!(
        diagnostics
            .blockers
            .contains(&"missing_feed:depth".to_string())
    );

    let mut stale_depth = high_confidence_liquidity_snapshot_with_entry();
    stale_depth
        .snapshot
        .latency
        .depth
        .as_mut()
        .expect("depth feed")
        .total_latency_ms = Some(config.liquidity.max_signal_latency_ms + 1);
    assert!(!high_confidence_snapshot_can_feed_strategy(
        &config,
        &stale_depth,
        DataHealth::Ready
    ));
}

#[test]
fn b_grade_non_execution_liquidity_no_longer_generates_legacy_candidate_position() {
    let config = Config::default();
    let mut decision = b_grade_decision();
    let snapshot = liquidity_snapshot(
        63_577.0,
        DataConfidence::Medium,
        OrderBookStatus::Ready,
        false,
    );

    apply_liquidity_snapshot_to_decision(
        &config,
        &live_window_at(63_577.0),
        &mut decision,
        DataHealth::Ready,
        snapshot,
    );

    assert!(decision.alpha_decision.is_none());
    assert!(decision.market_structure_context.is_none());
    assert_eq!(decision.advice, MarketAdvice::SmallSize);

    let text = format_scan_decision_cn(&decision);
    assert!(text.contains("Alpha未命中"));
    assert!(!text.contains("候选位置：触发位="));
    assert!(!text.contains("[扫描结果]"));
}

#[test]
fn liquidity_readiness_diagnostics_include_scan_decision_context() {
    let config = Config::default();
    let snapshot = liquidity_snapshot(63_577.0, DataConfidence::Low, OrderBookStatus::Stale, false);
    let mut decision = b_grade_decision();
    decision.reasons = vec![
        "1m/5m trend alignment is weak".to_string(),
        "fakeout rate is high".to_string(),
    ];
    mark_waiting_for_high_confidence(&mut decision);

    let diagnostics = liquidity_readiness_diagnostics_with_decision(
        liquidity_readiness_diagnostics(
            &config,
            DataHealth::WarmingUp,
            Duration::from_secs(5),
            50,
            Some(&snapshot),
            None,
        ),
        &decision,
    );

    assert_eq!(diagnostics.scan_minute, Some(3));
    assert_eq!(diagnostics.grade, Some(MarketGrade::B));
    assert_eq!(diagnostics.score, Some(60));
    assert!(
        diagnostics
            .blockers
            .contains(&"orderbook_not_ready:Stale".to_string())
    );
    assert!(
        diagnostics
            .decision_reasons
            .contains(&"1m/5m trend alignment is weak".to_string())
    );
    assert!(
        diagnostics
            .decision_reasons
            .contains(&"高可信盘口未就绪，跳过执行级分析".to_string())
    );
}

#[test]
fn b_grade_low_confidence_liquidity_does_not_generate_legacy_candidate() {
    let config = Config::default();
    let mut decision = b_grade_decision();
    let live_window = live_window_at(63_577.0);
    let liquidity_snapshot =
        liquidity_snapshot(63_577.0, DataConfidence::Low, OrderBookStatus::Stale, false);

    apply_liquidity_snapshot_to_decision(
        &config,
        &live_window,
        &mut decision,
        DataHealth::Ready,
        liquidity_snapshot,
    );

    let text = format_scan_decision_cn(&decision);

    assert_eq!(decision.advice, MarketAdvice::SmallSize);
    assert!(decision.alpha_decision.is_none());
    assert!(decision.market_structure_context.is_none());
    assert!(text.contains("Alpha未命中"));
    assert!(!text.contains("候选位置：触发位="));
    assert!(!text.contains("盘口缺depth/aggTrade/bookTicker"));
}

#[test]
fn high_confidence_liquidity_with_warming_data_does_not_output_legacy_candidate_position() {
    let config = Config::default();
    let mut decision = b_grade_decision();
    decision.data_health = DataHealth::WarmingUp;
    let live_window = live_window_at(63_577.0);
    let liquidity_snapshot = high_confidence_liquidity_snapshot_with_entry();

    apply_liquidity_snapshot_to_decision(
        &config,
        &live_window,
        &mut decision,
        DataHealth::WarmingUp,
        liquidity_snapshot,
    );

    let text = format_scan_decision_cn(&decision);

    assert_eq!(decision.advice, MarketAdvice::SmallSize);
    assert!(decision.alpha_decision.is_none());
    assert!(decision.market_structure_context.is_none());
    assert!(text.contains("Alpha未命中"));
    assert!(!text.contains("候选位置：触发位="));
    assert!(!text.contains("缺失数据：策略K线/现货确认预热"));
}

#[test]
fn high_confidence_liquidity_with_stale_data_reports_market_data_expired() {
    let config = Config::default();
    let mut decision = b_grade_decision();
    decision.data_health = DataHealth::Stale;
    let live_window = live_window_at(63_577.0);
    let liquidity_snapshot = high_confidence_liquidity_snapshot_with_entry();

    apply_liquidity_snapshot_to_decision(
        &config,
        &live_window,
        &mut decision,
        DataHealth::Stale,
        liquidity_snapshot,
    );

    let text = format_scan_decision_cn(&decision);

    assert_eq!(decision.advice, MarketAdvice::SmallSize);
    assert!(decision.market_structure_context.is_none());
    assert!(text.contains("Alpha未命中"));
    assert!(!text.contains("结构阶段=等待策略数据就绪"));
    assert!(!text.contains("缺失数据：策略行情过期"));
}

#[test]
fn realtime_mode_disables_observation_latch_by_default() {
    let config = Config::default();
    assert_eq!(config.liquidity.observation_latch_secs, 0);
}

#[test]
fn realtime_fallback_snapshot_does_not_generate_legacy_candidate_without_alpha() {
    let config = Config::default();
    let mut decision = b_grade_decision();
    let live_window = live_window_at(63_577.0);
    let current_snapshot =
        liquidity_snapshot(63_577.0, DataConfidence::Low, OrderBookStatus::Ready, false);

    assert!(!apply_realtime_fallback_snapshot_to_decision(
        &config,
        &live_window,
        &mut decision,
        DataHealth::Ready,
        Some(current_snapshot),
    ));

    assert!(decision.alpha_decision.is_none());
    assert!(decision.market_structure_context.is_none());
    let text = format_scan_decision_cn(&decision);
    assert!(text.contains("Alpha未命中"));
    assert!(!text.contains("候选位置：触发位="));
    assert!(!text.contains("第一目标="));
}

#[test]
fn readiness_diagnostics_separate_liquidity_readiness_from_data_health() {
    let config = Config::default();
    let snapshot = high_confidence_liquidity_snapshot_with_entry();

    let diagnostics = liquidity_readiness_diagnostics(
        &config,
        DataHealth::WarmingUp,
        Duration::from_secs(5),
        50,
        Some(&snapshot),
        None,
    );

    assert!(diagnostics.high_confidence_ready);
    assert!(
        diagnostics
            .blockers
            .contains(&"data_health_not_ready:WarmingUp".to_string())
    );
    assert!(diagnostics.missing_feeds.is_empty());
    assert_eq!(diagnostics.data_confidence, Some(DataConfidence::High));
    assert_eq!(diagnostics.orderbook_status, Some(OrderBookStatus::Ready));
    assert_eq!(diagnostics.snapshot_execution_grade, Some(true));
    assert_eq!(diagnostics.latency_execution_grade, Some(true));
}

#[test]
fn readiness_diagnostics_marks_stale_book_ticker_as_missing_feed() {
    let config = Config::default();
    let mut snapshot = high_confidence_liquidity_snapshot_with_entry();
    snapshot.snapshot.is_execution_grade = false;
    snapshot.snapshot.latency.is_execution_grade = false;
    let stale_latency = config.liquidity.max_signal_latency_ms + 1;
    snapshot.snapshot.latency.max_total_latency_ms = Some(stale_latency);
    snapshot
        .snapshot
        .latency
        .book_ticker
        .as_mut()
        .expect("book ticker feed")
        .total_latency_ms = Some(stale_latency);

    let diagnostics = liquidity_readiness_diagnostics(
        &config,
        DataHealth::Ready,
        Duration::from_secs(5),
        50,
        Some(&snapshot),
        None,
    );

    assert!(!diagnostics.high_confidence_ready);
    assert!(
        diagnostics
            .missing_feeds
            .contains(&"book_ticker".to_string())
    );
    assert!(
        diagnostics
            .blockers
            .contains(&"missing_feed:book_ticker".to_string())
    );
    assert!(diagnostics.blockers.contains(&format!(
        "max_total_latency_exceeded:{}>{}",
        stale_latency, config.liquidity.max_signal_latency_ms
    )));
}

#[tokio::test]
async fn waiting_for_high_confidence_skips_continuous_low_snapshots() {
    let config = Config::default();
    let low = liquidity_snapshot(63_577.0, DataConfidence::Low, OrderBookStatus::Stale, false);
    let mut snapshots = VecDeque::from([low.clone(), low]);

    let result = wait_for_high_confidence_snapshot(
        &config,
        DataHealth::Ready,
        Duration::from_millis(1),
        Duration::from_millis(1),
        || std::future::ready(Ok(snapshots.pop_front())),
    )
    .await
    .expect("wait should not error");

    assert!(result.snapshot.is_none());
    assert!(result.last_snapshot.is_some());
    assert!(!result.diagnostics.high_confidence_ready);
    assert_eq!(result.diagnostics.poll_count, 1);
    assert!(
        result
            .diagnostics
            .blockers
            .contains(&"data_confidence_not_high:Low".to_string())
    );
    assert!(
        result
            .diagnostics
            .blockers
            .contains(&"orderbook_not_ready:Stale".to_string())
    );
}

#[tokio::test]
async fn waiting_for_high_confidence_uses_second_ready_snapshot() {
    let config = Config::default();
    let low = liquidity_snapshot(63_577.0, DataConfidence::Low, OrderBookStatus::Stale, false);
    let high = high_confidence_liquidity_snapshot_with_entry();
    let mut snapshots = VecDeque::from([low, high]);

    let result = wait_for_high_confidence_snapshot(
        &config,
        DataHealth::Ready,
        Duration::from_millis(50),
        Duration::from_millis(1),
        || std::future::ready(Ok(snapshots.pop_front())),
    )
    .await
    .expect("wait should not error");
    assert!(result.diagnostics.high_confidence_ready);
    let snapshot = result.snapshot.expect("second snapshot should be accepted");

    let mut decision = b_grade_decision();
    let live_window = live_window_at(99_120.0);
    apply_liquidity_snapshot_to_decision(
        &config,
        &live_window,
        &mut decision,
        DataHealth::Ready,
        snapshot,
    );

    assert!(decision.alpha_decision.is_none());
    assert!(decision.market_structure_context.is_none());
}

#[tokio::test]
async fn waiting_for_high_confidence_times_out_stuck_fetch() {
    let config = Config::default();
    let started = std::time::Instant::now();

    let result = wait_for_high_confidence_snapshot(
        &config,
        DataHealth::Ready,
        Duration::from_millis(5),
        Duration::from_millis(1),
        || async {
            tokio::time::sleep(Duration::from_secs(60)).await;
            Ok(None)
        },
    )
    .await
    .expect("stuck fetch should be treated as not ready");

    assert!(result.snapshot.is_none());
    assert!(started.elapsed() < Duration::from_millis(250));
    assert!(
        result
            .diagnostics
            .blockers
            .iter()
            .any(|blocker| blocker.contains("liquidity_fetch_timeout"))
    );
}

#[test]
fn b_grade_high_confidence_entry_no_longer_uses_legacy_candidate_execution() {
    let config = Config::default();
    let mut decision = b_grade_decision();
    decision.features.kline_structure = KlineStructureSnapshot {
        ready: true,
        bias: KlineStructureBias::Long,
        setup: KlineStructureSetup::LongSweepReclaim,
        range_high_35: Some(99_700.0),
        range_low_35: Some(99_000.0),
        mid_35: Some(99_350.0),
        position_in_range: Some(0.65),
        quality_score: 75,
        sweep_reclaim: true,
    };

    apply_liquidity_snapshot_to_decision(
        &config,
        &live_window_at(99_030.0),
        &mut decision,
        DataHealth::Ready,
        high_confidence_liquidity_snapshot_with_entry_at(99_030.0),
    );

    assert!(decision.alpha_decision.is_none());
    assert!(decision.market_structure_context.is_none());
    assert!(
        !decision
            .reasons
            .iter()
            .any(|reason| reason.contains("B级仅候选"))
    );
    let text = format_scan_decision_cn(&decision);
    assert!(text.contains("Alpha未命中"));
    assert!(!text.contains("候选位置：触发位="));
}

#[test]
fn a_minus_high_confidence_entry_can_execute_when_structure_agrees() {
    let config = Config::default();
    let mut decision = a_minus_decision_with_35k_bias(KlineStructureBias::Long);

    apply_liquidity_snapshot_to_decision(
        &config,
        &live_window_at(99_030.0),
        &mut decision,
        DataHealth::Ready,
        high_confidence_liquidity_snapshot_with_entry_at(99_030.0),
    );

    assert!(decision.alpha_decision.is_none());
    assert!(decision.market_structure_context.is_none());
    assert_eq!(decision.advice, MarketAdvice::SmallSize);
    let text = format_scan_decision_cn(&decision);
    assert!(text.contains("Alpha未命中"));
    assert!(!text.contains("执行结论=可执行"));
    assert!(!text.contains("交易位置：触发位="));
}

#[test]
fn a_minus_high_confidence_entry_blocks_when_35k_structure_conflicts() {
    let config = Config::default();
    let mut decision = a_minus_decision_with_35k_bias(KlineStructureBias::Long);
    decision.features.kline_structure.bias = KlineStructureBias::Short;
    decision.features.kline_structure.setup = KlineStructureSetup::ShortSweepRejection;
    decision.reasons = vec!["35K structure bias short".into()];

    apply_liquidity_snapshot_to_decision(
        &config,
        &live_window_at(99_120.0),
        &mut decision,
        DataHealth::Ready,
        high_confidence_liquidity_snapshot_with_entry(),
    );

    assert!(decision.alpha_decision.is_none());
    assert!(decision.market_structure_context.is_none());
    assert_eq!(decision.advice, MarketAdvice::SmallSize);
    let text = format_scan_decision_cn(&decision);
    assert!(text.contains("Alpha未命中"));
    assert!(!text.contains("35K结构冲突"));
    assert!(!text.contains("候选位置：触发位="));
}
