use super::super::display::HeartbeatDecisionSnapshot;
use super::helpers::*;

#[test]
fn terminal_pulse_style_is_optional_and_preserves_content() {
    let text = "[保活] 22:56:59 | BTC 60586.2 | 数据 OK | age K246ms/P0ms/L无 | 源 不可用 | 异常 OI过期 | Poly 换期\n[Poly] 5m 最可能=Up 63.5% 最不可能=Down 36.5% 状态=实时 约束=通过\n[拥挤] 空73 > 多60";

    assert_eq!(style_terminal_pulse(text, false), text);
    let styled = style_terminal_pulse(text, true);
    assert!(styled.starts_with("\u{1b}[38;5;65m"));
    assert!(styled.contains("\u{1b}[38;5;40m[保活]\u{1b}[38;5;65m"));
    assert!(styled.contains("\u{1b}[38;5;65m 22:56:59 | BTC 60586.2"));
    assert!(styled.contains("\u{1b}[38;5;40m数据 OK\u{1b}[38;5;65m"));
    assert!(styled.contains("\u{1b}[38;5;179m源 不可用\u{1b}[38;5;65m"));
    assert!(styled.contains("\u{1b}[1;38;5;203m异常 OI过期\u{1b}[38;5;65m"));
    assert!(styled.contains("\u{1b}[38;5;179mPoly 换期\u{1b}[38;5;65m"));
    assert!(styled.contains("\u{1b}[38;5;40m[Poly]\u{1b}[38;5;65m"));
    assert!(styled.contains("\u{1b}[38;5;40m状态=实时\u{1b}[38;5;65m"));
    assert!(styled.contains("\u{1b}[38;5;40m约束=通过\u{1b}[38;5;65m"));
    assert!(styled.contains("\u{1b}[38;5;40m[拥挤]\u{1b}[38;5;65m"));
    assert!(styled.ends_with("\u{1b}[0m"));
    for old_code in ["\u{1b}[1;34m", "\u{1b}[1;35m", "\u{1b}[1;36m"] {
        assert!(
            !styled.contains(old_code),
            "unexpected old color: {old_code:?}"
        );
    }
}

#[test]
fn signal_panel_style_distinguishes_candidate_and_executable_directions() {
    let text = "[候选信号]\n[执行做多]\n[执行做空]\n[结算WIN]\n[结算LOSS]\n[观察结算]\n结果=WIN\n结果=LOSS";

    assert_eq!(style_terminal_pulse(text, false), text);
    let styled = style_terminal_pulse(text, true);

    assert!(styled.contains("\u{1b}[38;5;179m[候选信号]\u{1b}[38;5;65m"));
    assert!(styled.contains("\u{1b}[1;38;5;48m[执行做多]\u{1b}[38;5;65m"));
    assert!(styled.contains("\u{1b}[1;38;5;48m[执行做空]\u{1b}[38;5;65m"));
    assert!(styled.contains("\u{1b}[1;38;5;48m[结算WIN]\u{1b}[38;5;65m"));
    assert!(styled.contains("\u{1b}[1;38;5;203m[结算LOSS]\u{1b}[38;5;65m"));
    assert!(styled.contains("\u{1b}[38;5;40m[观察结算]\u{1b}[38;5;65m"));
    assert!(styled.contains("\u{1b}[1;38;5;48m结果=WIN\u{1b}[38;5;65m"));
    assert!(styled.contains("\u{1b}[1;38;5;203m结果=LOSS\u{1b}[38;5;65m"));
}

#[test]
fn alpha_signal_panel_marks_blocked_alpha_as_candidate() {
    let mut decision = b_grade_decision();
    decision.alpha_decision = Some(test_alpha_decision(
        MarketDirection::Short,
        false,
        vec!["waiting for alpha liquidity confirmation".to_string()],
    ));

    let text = format_scan_decision_cn(&decision);

    assert!(text.starts_with("+-- [候选信号]"));
    assert!(text.contains("策略=R2S-HQ | 方向=偏空 | 执行=NO"));
    assert!(text.contains("参考先验EV=+0.300R | 研究排序=92 | 盘口确认=未通过"));
    assert!(text.contains("卡点=waiting for alpha liquidity confirmation"));
}

#[test]
fn alpha_signal_panel_marks_executable_long_and_short() {
    for (direction, header) in [
        (MarketDirection::Long, "[执行做多]"),
        (MarketDirection::Short, "[执行做空]"),
    ] {
        let mut decision = b_grade_decision();
        let mut alpha = test_alpha_decision(direction, true, Vec::new());
        alpha.execution_allowed = true;
        alpha.shadow_only = false;
        decision.alpha_decision = Some(alpha);

        let text = format_scan_decision_cn(&decision);

        assert!(text.starts_with(&format!("+-- {header}")));
        assert!(text.contains("执行=YES"));
        assert!(text.contains("盘口确认=通过"));
        assert!(text.contains("卡点=无"));
    }
}

#[test]
fn first_heartbeat_waits_for_one_full_interval() {
    assert_eq!(quiet_heartbeat_first_tick_delay_secs(), 60);
}

#[test]
fn heartbeat_cn_reports_live_status_without_legacy_scan_hint() {
    let config = Config::default();
    let now = Utc
        .timestamp_millis_opt(12 * 60_000)
        .single()
        .expect("valid ts");
    let live_window = LiveWindowState {
        window_open: 63_600.0,
        current_price: 63_700.0,
        window_ret: 0.0015,
        window_cross_count: 1,
        minute_in_window: 2,
        last_update: now - chrono::Duration::milliseconds(246),
        price_last_update: now,
        price_source: Default::default(),
        liquidity_last_update: None,
    };
    let health = HealthStatus {
        futures_last_update: now,
        spot_last_update: now,
        oi_last_update: Some(now),
        warming_up: false,
        ws_reconnecting: false,
    };

    let text =
        format_strategy_heartbeat_cn(&config, &live_window, &health, now, None, None, None, None);

    assert!(text.contains("[保活]"));
    assert!(text.contains("W2 |"));
    assert!(text.contains("BTC 63700.0"));
    assert!(text.contains("背景 震荡50·中性"));
    assert!(text.contains("10m 等待首次评估"));
    assert!(!text.contains("A —"));
    assert!(!text.contains("| A "));
    assert!(text.contains("数据 OK"));
    assert!(text.contains("age K246ms/P0ms/L无"));
    assert!(text.contains("源 不可用"));
    for verbose_label in [
        "策略运行中",
        "实时Alpha",
        "当前价=",
        "价格源=",
        "K线背景=",
        "背景偏向=",
        "Alpha数据=",
        "K线age=",
        "价格age=",
        "盘口age=",
    ] {
        assert!(!text.contains(verbose_label), "unexpected: {verbose_label}");
    }
    assert!(!text.contains("旧扫描点"));
    assert!(!text.contains("老扫描点"));
    assert!(!text.contains("下个"));
}

#[test]
fn heartbeat_cn_separates_fresh_alpha_data_from_stale_oi() {
    let config = Config::default();
    let now = Utc
        .timestamp_millis_opt(12 * 60_000)
        .single()
        .expect("valid ts");
    let live_window = LiveWindowState {
        window_open: 63_600.0,
        current_price: 63_700.0,
        window_ret: 0.0015,
        window_cross_count: 1,
        minute_in_window: 2,
        last_update: now - chrono::Duration::milliseconds(304),
        price_last_update: now - chrono::Duration::milliseconds(406),
        price_source: CurrentPriceSource::AggTradeLast,
        liquidity_last_update: Some(now - chrono::Duration::milliseconds(406)),
    };
    let health = HealthStatus {
        futures_last_update: now,
        spot_last_update: now,
        oi_last_update: Some(now - chrono::Duration::hours(24)),
        warming_up: false,
        ws_reconnecting: false,
    };

    let text =
        format_strategy_heartbeat_cn(&config, &live_window, &health, now, None, None, None, None);

    assert!(text.contains("数据 OK"));
    assert!(text.contains("异常 OI过期"));
    assert!(text.contains("age K304ms/P406ms/L406ms"));
    assert!(!text.contains("源 "));
}

#[test]
fn heartbeat_cn_separates_background_decision_and_alpha_direction() {
    let config = Config::default();
    let now = Utc
        .timestamp_millis_opt(12 * 60_000)
        .single()
        .expect("valid ts");
    let live_window = LiveWindowState {
        window_open: 63_800.0,
        current_price: 63_750.0,
        window_ret: -0.0008,
        window_cross_count: 0,
        minute_in_window: 4,
        last_update: now,
        price_last_update: now,
        price_source: CurrentPriceSource::AggTradeLast,
        liquidity_last_update: Some(now),
    };
    let health = HealthStatus {
        futures_last_update: now,
        spot_last_update: now,
        oi_last_update: Some(now),
        warming_up: false,
        ws_reconnecting: false,
    };
    let regime = MarketRegimeSnapshot {
        regime: MarketRegime::Pullback,
        direction: MarketDirection::Long,
        confidence: 71,
        change_event: Some("CUSUM向上".to_string()),
        reasons: vec!["CUSUM向上".to_string()],
    };
    let decision = HeartbeatDecisionSnapshot {
        state: MarketState::TrendDown,
        direction: MarketDirection::Short,
        alpha_rule_label: Some("R2S-HQ".to_string()),
        alpha_direction: Some(MarketDirection::Short),
    };

    let text = format_strategy_heartbeat_cn(
        &config,
        &live_window,
        &health,
        now,
        None,
        None,
        Some(&regime),
        Some(&decision),
    );

    assert!(text.contains("背景 回抽71·多"));
    assert!(text.contains("10m 下行·空"));
    assert!(text.contains("A R2S-HQ·空"));
    assert!(text.contains("age K0ms/P0ms/L0ms"));
}

#[test]
fn quiet_runtime_heartbeat_is_one_minute() {
    assert_eq!(quiet_heartbeat_interval_secs(), 60);
}

#[test]
fn simple_poly_rollover_state_stays_on_the_heartbeat_line() {
    let text = append_polymarket_status_cn("[保活] core".to_string(), "[Poly] 状态=等待换期");

    assert_eq!(text, "[保活] core | Poly 换期");
}

#[test]
fn detailed_poly_status_keeps_its_own_line() {
    let text = append_polymarket_status_cn(
        "[保活] core".to_string(),
        "[Poly] 5m 最可能=Up 63.5% 状态=实时",
    );

    assert_eq!(text, "[保活] core\n[Poly] 5m 最可能=Up 63.5% 状态=实时");
}

#[test]
fn heartbeat_cn_reports_warmup_progress_and_estimated_minutes() {
    let config = Config::default();
    let now = Utc
        .timestamp_millis_opt(12 * 60_000)
        .single()
        .expect("valid ts");
    let live_window = LiveWindowState {
        window_open: 63_600.0,
        current_price: 63_700.0,
        window_ret: 0.0015,
        window_cross_count: 1,
        minute_in_window: 2,
        last_update: now,
        price_last_update: now,
        price_source: Default::default(),
        liquidity_last_update: None,
    };
    let health = HealthStatus {
        futures_last_update: now,
        spot_last_update: now,
        oi_last_update: Some(now),
        warming_up: true,
        ws_reconnecting: false,
    };
    let warmup = WarmupStatus {
        futures_1m_have: 20,
        futures_1m_required: futures_1m_warmup_required(&config),
        spot_1m_have: 40,
        spot_1m_required: spot_1m_warmup_required(&config),
    };

    let text = format_strategy_heartbeat_cn(
        &config,
        &live_window,
        &health,
        now,
        Some(&warmup),
        None,
        None,
        None,
    );

    assert!(text.contains("数据 OK"));
    assert!(text.contains("age K0ms/P0ms/L无"));
    assert!(text.contains("源 不可用"));
    assert!(text.contains("预热 合约1m 20/99, 现货1m 40/60, 预计约79分钟"));
    assert!(!text.contains("仅提示,不阻断实时盘口/Alpha/样本收集"));
    assert!(!text.contains("样本="));
}

#[test]
fn quiet_startup_summary_uses_alpha_layers_without_legacy_seed_or_scan_language() {
    let live_window = LiveWindowState {
        window_open: 64_000.0,
        current_price: 64_000.0,
        window_ret: 0.0,
        window_cross_count: 0,
        minute_in_window: 2,
        last_update: Utc::now(),
        price_last_update: Utc::now(),
        price_source: CurrentPriceSource::AggTradeLast,
        liquidity_last_update: Some(Utc::now()),
    };
    let mut app = test_app_with_live_window(live_window);
    app.config.alpha.live = vec![crate::alpha::AlphaRuleId::R2sHq.label().to_string()];
    app.config.alpha.paper = vec![
        crate::alpha::AlphaRuleId::S2cShortOiDepthCvd
            .label()
            .to_string(),
    ];
    app.config.alpha.research = vec![crate::alpha::AlphaRuleId::E3rShort.label().to_string()];
    app.config.cross_market_probability.enabled = true;

    let text = format_quiet_startup_summary(&app);

    assert!(text.starts_with("[STRATEGY]"));
    assert!(text.contains("LIVE 1"));
    assert!(text.contains("PAPER 1"));
    assert!(
        text.contains("RESEARCH 0"),
        "retired IDs must not inflate the runtime count"
    );
    assert!(text.contains("XPA 10m"));
    assert!(text.contains("TMP aligned"));
    assert!(text.contains("POLY 2x5m"));
    assert!(!text.contains("R2S-ST-FAR"));
    assert!(!text.contains("策略模式："));
    assert!(!text.contains("启动历史种子"));
    assert!(!text.contains("样本参考"));
    assert!(!text.contains("扫描点"));
    assert!(!text.contains("35K"));
}

#[test]
fn quiet_startup_brief_is_four_compact_semantically_colored_lines() {
    let live_window = LiveWindowState {
        window_open: 64_000.0,
        current_price: 64_000.0,
        window_ret: 0.0,
        window_cross_count: 0,
        minute_in_window: 2,
        last_update: Utc::now(),
        price_last_update: Utc::now(),
        price_source: CurrentPriceSource::AggTradeLast,
        liquidity_last_update: Some(Utc::now()),
    };
    let app = test_app_with_live_window(live_window);
    let lines = [
        format_quiet_runtime_startup(&app.config),
        format_quiet_settlement_startup_summary(&app).expect("compact settlement summary"),
        format_quiet_startup_summary(&app),
        super::super::runtime::format_quiet_market_startup().to_string(),
    ];

    for line in &lines {
        assert!(!line.contains('\n'));
        assert!(
            line.chars().count() <= 100,
            "startup line is too wide: {line}"
        );
    }
    let brief = lines.join("\n");
    for label in ["[RUNTIME]", "[SETTLEMENT]", "[STRATEGY]", "[MARKET]"] {
        assert!(brief.contains(label));
    }
    for old in [
        "策略服务启动：",
        "结算控制面：",
        "策略模式：",
        "行情连接已启动：",
        "settlement-trace --id",
    ] {
        assert!(!brief.contains(old), "compact brief retained {old:?}");
    }

    let styled = style_terminal_pulse(&brief, true);
    assert!(styled.starts_with("\u{1b}[38;5;65m"));
    for label in ["[RUNTIME]", "[SETTLEMENT]", "[STRATEGY]", "[MARKET]"] {
        assert!(styled.contains(&format!("\u{1b}[38;5;40m{label}\u{1b}[38;5;65m")));
    }
    for healthy in ["LIQUIDITY LINKED", "WAL/DEFERRED", "LIVE ", "STREAMS ARMED"] {
        assert!(styled.contains(&format!("\u{1b}[1;38;5;48m{healthy}\u{1b}[38;5;65m")));
    }
    for white in ["\u{1b}[37m", "\u{1b}[97m", "\u{1b}[38;5;15m"] {
        assert!(!styled.contains(white));
    }
}

#[test]
fn realtime_display_emits_live_alpha_candidates_and_throttles_same_minute() {
    let mut config = Config::default();
    config.alpha.live = vec![
        crate::alpha::AlphaRuleId::R2sHq.label().to_string(),
        crate::alpha::AlphaRuleId::S2cShortOiDepthCvd
            .label()
            .to_string(),
    ];
    let mut last_idle_minute = None;
    let mut first_idle = b_grade_decision();
    first_idle.ts = 121_000;
    let mut second_idle_same_minute = b_grade_decision();
    second_idle_same_minute.ts = 145_000;
    let mut next_minute_idle = b_grade_decision();
    next_minute_idle.ts = 180_000;
    let mut alpha_hit_same_minute = b_grade_decision();
    alpha_hit_same_minute.ts = 150_000;
    alpha_hit_same_minute.features.market_regime = MarketRegimeSnapshot {
        regime: MarketRegime::Breakout,
        direction: MarketDirection::Long,
        confidence: 84,
        change_event: Some("CUSUM向上".to_string()),
        reasons: vec!["CUSUM向上".to_string(), "盘口顺向".to_string()],
    };
    alpha_hit_same_minute.alpha_decision = Some(test_alpha_decision(
        MarketDirection::Short,
        true,
        Vec::new(),
    ));
    let mut b_tier_alpha = b_grade_decision();
    b_tier_alpha.ts = 240_000;
    b_tier_alpha.alpha_decision = Some(crate::alpha::AlphaDecision::from_signal(
        crate::alpha::AlphaSignal {
            rule_id: crate::alpha::AlphaRuleId::S2cShortOiDepthCvd,
            rule_label: crate::alpha::AlphaRuleId::S2cShortOiDepthCvd
                .label()
                .to_string(),
            direction: MarketDirection::Short,
            score: 64,
            expectancy_grade: crate::alpha::AlphaExpectancyGrade::B,
            win_rate: 0.66,
            expectancy_r: 0.19,
            min_liquidity_score: 60,
            matched: true,
            reasons: vec!["test b alpha".to_string()],
        },
    ));

    assert!(!should_emit_realtime_display(
        &config,
        &first_idle,
        &mut last_idle_minute
    ));
    assert!(!should_emit_realtime_display(
        &config,
        &second_idle_same_minute,
        &mut last_idle_minute
    ));
    assert!(should_emit_realtime_display(
        &config,
        &alpha_hit_same_minute,
        &mut last_idle_minute
    ));
    assert!(!should_emit_realtime_display(
        &config,
        &alpha_hit_same_minute,
        &mut last_idle_minute
    ));
    assert!(!should_emit_realtime_display(
        &config,
        &next_minute_idle,
        &mut last_idle_minute
    ));
    assert!(should_emit_realtime_display(
        &config,
        &b_tier_alpha,
        &mut last_idle_minute
    ));

    let alpha_text = format_scan_decision_cn(&alpha_hit_same_minute);
    assert!(alpha_text.contains("机会\n  周期=10m | 方向=偏空"));
    assert!(alpha_text.contains("市场状态=向上突破 | 置信度=84"));
    assert!(alpha_text.contains("CUSUM向上"));
    assert!(alpha_text.contains("时间\n  捕获="));
    assert!(alpha_text.contains("延迟 捕获→确认="));
    assert!(alpha_text.contains("参考等级=S | 研究排序=92"));
    assert!(alpha_text.contains("参考先验EV=+0.300R"));
    assert!(alpha_text.contains("执行\n  false"));
    assert!(alpha_text.contains("事件合约\n"));
    assert!(alpha_text.contains("盘口诊断=无快照"));
    assert!(!alpha_text.contains("实时胜率"));
    assert!(!alpha_text.contains("回测基准"));
    assert!(!alpha_text.contains("原因："));
}

#[test]
fn event_contract_alpha_display_uses_fixed_expiry_without_tp_sl() {
    let mut decision = b_grade_decision();
    let mut alpha = test_alpha_decision(MarketDirection::Short, true, Vec::new());
    alpha.plan = Some(crate::alpha::AlphaPositionPlan {
        entry_price: 63_000.0,
        entry_zone_low: 62_998.0,
        entry_zone_high: 63_002.0,
    });
    decision.alpha_decision = Some(alpha);

    let text = format_scan_decision_cn(&decision);

    assert!(text.contains("固定结算=10m"));
    assert!(text.contains("参考先验EV="));
    assert!(text.contains("研究排序="));
    assert!(!text.contains("止损="));
    assert!(!text.contains("目标="));
}

#[test]
fn realtime_display_hides_paper_but_emits_unconfirmed_live_candidate() {
    let mut config = Config::default();
    config.alpha.live = vec![crate::alpha::AlphaRuleId::R2sHq.label().to_string()];
    config.alpha.paper = vec![
        crate::alpha::AlphaRuleId::S2cShortOiDepthCvd
            .label()
            .to_string(),
    ];
    let mut last_display_minute = None;

    let mut paper = b_grade_decision();
    let mut paper_alpha = test_alpha_decision(MarketDirection::Short, true, Vec::new());
    paper_alpha.signal.rule_id = crate::alpha::AlphaRuleId::S2cShortOiDepthCvd;
    paper_alpha.signal.rule_label = crate::alpha::AlphaRuleId::S2cShortOiDepthCvd
        .label()
        .to_string();
    paper.alpha_decision = Some(paper_alpha);

    let mut unconfirmed_live = b_grade_decision();
    unconfirmed_live.alpha_decision = Some(test_alpha_decision(
        MarketDirection::Short,
        false,
        vec!["CVD反向".to_string()],
    ));

    assert!(!should_emit_realtime_display(
        &config,
        &paper,
        &mut last_display_minute,
    ));
    assert!(should_emit_realtime_display(
        &config,
        &unconfirmed_live,
        &mut last_display_minute,
    ));
}

#[test]
fn realtime_alpha_path_does_not_generate_legacy_structure_without_alpha_match() {
    let config = Config::default();
    let mut decision = b_grade_decision();
    decision.alpha_candidates.clear();
    let live_window = LiveWindowState {
        window_open: 64_500.0,
        current_price: 64_520.0,
        window_ret: 0.0003,
        window_cross_count: 1,
        minute_in_window: 2,
        last_update: Utc::now(),
        price_last_update: Utc::now(),
        price_source: Default::default(),
        liquidity_last_update: None,
    };

    apply_liquidity_snapshot_to_decision(
        &config,
        &live_window,
        &mut decision,
        DataHealth::Ready,
        high_confidence_liquidity_snapshot_with_entry(),
    );

    assert!(decision.alpha_decision.is_none());
    assert!(decision.market_structure_context.is_none());
    let text = format_scan_decision_cn(&decision);
    assert!(text.contains("Alpha未命中"));
    assert!(!text.contains("[扫描结果]"));
    assert!(!text.contains("候选位置"));
    assert!(!text.contains("交易模板"));
}

#[test]
fn scan_decision_cn_is_visible_without_tracing_logs() {
    let text = format_scan_decision_cn(&MarketDecision {
        ts: 1,
        window_start: 0,
        scan_minute: 3,
        data_health: DataHealth::Ready,
        grade: MarketGrade::C,
        state: MarketState::Chop,
        direction: MarketDirection::Range,
        advice: MarketAdvice::NoTrade,
        severity: AlertSeverity::Warning,
        score: 40,
        oi_state: OiState::Healthy,
        reasons: vec!["盘口低可信，只允许观察".into()],
        alpha_decision: None,
        alpha_candidates: Vec::new(),
        alpha_window_event: None,
        alpha_triggered_now: Vec::new(),
        market_structure_context: None,
        liquidity_context: None,
        features: FeatureSnapshot::default(),
    });

    assert!(text.contains("[实时观察] 第3分钟"));
    assert!(text.contains("Alpha未命中"));
    assert!(text.contains("行情噪音存在，持续过滤中"));
    assert!(text.contains("执行=false"));
    assert!(!text.contains("10分钟结论"));
    assert!(!text.contains("主策略="));
    assert!(!text.contains("原因："));
    assert!(!text.contains("盘口低可信，只允许观察"));
}

#[test]
fn scan_decision_cn_hides_key_levels_below_b_grade() {
    let mut decision = MarketDecision {
        ts: 1,
        window_start: 0,
        scan_minute: 5,
        data_health: DataHealth::Ready,
        grade: MarketGrade::C,
        state: MarketState::Chop,
        direction: MarketDirection::Range,
        advice: MarketAdvice::NoTrade,
        severity: AlertSeverity::Warning,
        score: 45,
        oi_state: OiState::Healthy,
        reasons: vec!["质量不足".into()],
        alpha_decision: None,
        alpha_candidates: Vec::new(),
        alpha_window_event: None,
        alpha_triggered_now: Vec::new(),
        market_structure_context: Some(crate::market_structure::MarketStructureContext {
            setup_type: crate::market_structure::SetupType::UpperSweepFailureShort,
            phase: crate::market_structure::MarketStructurePhase::ObserveTrigger,
            trigger_level: Some(63_500.0),
            confirmation_level: Some(63_450.0),
            entry_zone: Some(crate::market_structure::PriceZone {
                low: 63_400.0,
                high: 63_450.0,
            }),
            invalidation_level: Some(63_560.0),
            first_target: Some(63_200.0),
            safety_buffer_grade: crate::market_structure::SafetyBufferGrade::C,
            liquidity_reason: "只观察".to_string(),
            execution_allowed: false,
        }),
        liquidity_context: Some(high_confidence_liquidity_snapshot_with_entry()),
        features: FeatureSnapshot::default(),
    };
    decision
        .liquidity_context
        .as_mut()
        .and_then(|snapshot| snapshot.snapshot.liquidity_map.monitor.as_mut())
        .expect("monitor")
        .trade_flow = Some(crate::liquidity::domain::types::TradeFlowSummary {
        price_change_10s_bps: Some(1.0),
        price_change_60s_bps: Some(3.0),
        realized_volatility_60s_bps: None,
        realized_volatility_180s_bps: None,
        realized_volatility_600s_bps: None,
        realized_volatility: Default::default(),
        cvd_delta_10s: 2.0,
        cvd_delta_60s: 5.0,
        cvd_trend: crate::liquidity::domain::types::CvdTrend::Up,
        price_volume_relation: crate::liquidity::domain::types::PriceVolumeRelation::Consistent,
        flow_windows: Vec::new(),
        flow_decay_score: 0.0,
        multi_window_flow_state: crate::liquidity::domain::types::MultiWindowFlowState::Unavailable,
        window_10s: crate::liquidity::domain::types::TradeWindowFlow {
            aggressive_buy_qty: 3.0,
            aggressive_sell_qty: 1.0,
            net_qty: 2.0,
        },
        window_60s: crate::liquidity::domain::types::TradeWindowFlow {
            aggressive_buy_qty: 8.0,
            aggressive_sell_qty: 3.0,
            net_qty: 5.0,
        },
    });

    let text = format_scan_decision_cn(&decision);

    assert!(text.contains("[实时观察]"));
    assert!(text.contains("Alpha未命中"));
    assert!(text.contains("行情噪音存在，持续过滤中"));
    assert!(text.contains("执行=false"));
    assert!(!text.contains("10分钟结论"));
    assert!(!text.contains("结构观察："));
    assert!(!text.contains("交易位置："));
    assert!(!text.contains("候选位置："));
    assert!(!text.contains("触发位=63500.00"));
    assert!(!text.contains("盘口诊断="));
    assert!(!text.contains("旧结构="));
    assert!(!text.contains("原因："));
}

#[test]
fn c_grade_waiting_for_high_confidence_reports_grade_gate_first() {
    let text = format_legacy_decision_cn_for_test(&MarketDecision {
        ts: 1,
        window_start: 0,
        scan_minute: 3,
        data_health: DataHealth::Ready,
        grade: MarketGrade::C,
        state: MarketState::Chop,
        direction: MarketDirection::Range,
        advice: MarketAdvice::NoTrade,
        severity: AlertSeverity::Warning,
        score: 45,
        oi_state: OiState::Healthy,
        reasons: vec![
            "10m window up but 1m momentum is retracing".into(),
            "高可信盘口未就绪，跳过执行级分析".into(),
        ],
        alpha_decision: None,
        alpha_candidates: Vec::new(),
        alpha_window_event: None,
        alpha_triggered_now: Vec::new(),
        market_structure_context: None,
        liquidity_context: None,
        features: FeatureSnapshot::default(),
    });

    assert!(text.contains("结构阶段=等级不足，未进入结构判断"));
    assert!(text.contains("卡点=等级不足"));
    assert!(text.contains("关键位点=仅A/B展示"));
    assert!(!text.contains("结构阶段=未接入"));
    assert!(!text.contains("结构阶段=等待高可信盘口"));
    assert!(!text.contains("关键位点=等待高可信盘口"));
    assert!(!text.contains("高可信盘口未就绪"));
}

#[test]
fn low_grade_decision_does_not_add_high_confidence_wait_reason() {
    let mut decision = d_grade_decision();

    mark_waiting_for_high_confidence(&mut decision);

    assert!(
        !decision
            .reasons
            .iter()
            .any(|reason| reason.contains("高可信盘口未就绪"))
    );
    let text = format_legacy_decision_cn_for_test(&decision);
    assert!(text.contains("结构阶段=等级不足，未进入结构判断"));
    assert!(!text.contains("未接入"));
}

#[test]
fn short_decision_never_displays_long_candidate_target_above_price() {
    let config = Config::default();
    let mut decision = a_minus_decision_with_35k_bias(KlineStructureBias::Short);

    apply_liquidity_snapshot_to_decision(
        &config,
        &live_window_at(99_120.0),
        &mut decision,
        DataHealth::Ready,
        high_confidence_liquidity_snapshot_with_entry(),
    );

    assert!(decision.alpha_decision.is_none());
    assert!(decision.market_structure_context.is_none());
    let text = format_scan_decision_cn(&decision);
    assert!(text.contains("Alpha未命中"));
    assert!(!text.contains("第一目标="));
}

#[test]
fn scan_decision_cn_shows_trade_location_fields() {
    let text = format_legacy_decision_cn_for_test(&MarketDecision {
        ts: 1,
        window_start: 0,
        scan_minute: 5,
        data_health: DataHealth::Ready,
        grade: MarketGrade::A,
        state: MarketState::LiquiditySweep,
        direction: MarketDirection::Long,
        advice: MarketAdvice::AllowTrade,
        severity: AlertSeverity::Info,
        score: 82,
        oi_state: OiState::Healthy,
        reasons: vec!["下沿扫流动性失败，重新站回区间".into()],
        alpha_decision: None,
        alpha_candidates: Vec::new(),
        alpha_window_event: None,
        alpha_triggered_now: Vec::new(),
        market_structure_context: Some(crate::market_structure::MarketStructureContext {
            setup_type: crate::market_structure::SetupType::LowerSweepFailureLong,
            phase: crate::market_structure::MarketStructurePhase::EntryWindowOpen,
            trigger_level: Some(63_250.0),
            confirmation_level: Some(63_280.0),
            entry_zone: Some(crate::market_structure::PriceZone {
                low: 63_280.0,
                high: 63_340.0,
            }),
            invalidation_level: Some(63_210.0),
            first_target: Some(63_470.0),
            safety_buffer_grade: crate::market_structure::SafetyBufferGrade::A,
            liquidity_reason: "下方卖侧流动性已扫，买墙吸收确认".to_string(),
            execution_allowed: true,
        }),
        liquidity_context: None,
        features: FeatureSnapshot::default(),
    });

    assert!(text.contains("交易模板=下扫失败做多"));
    assert!(text.contains("触发位=63250.00"));
    assert!(text.contains("确认位=63280.00"));
    assert!(text.contains("开仓区=63280.00-63340.00"));
    assert!(text.contains("失效位=63210.00"));
    assert!(text.contains("第一目标=63470.00"));
    assert!(text.contains("流动性=下方卖侧流动性已扫，买墙吸收确认"));
}

#[test]
fn scan_decision_cn_reports_safety_buffer_before_generic_candidate_blocker() {
    let text = format_legacy_decision_cn_for_test(&MarketDecision {
        ts: 1,
        window_start: 0,
        scan_minute: 0,
        data_health: DataHealth::Ready,
        grade: MarketGrade::AMinus,
        state: MarketState::TrendDown,
        direction: MarketDirection::Short,
        advice: MarketAdvice::NoTrade,
        severity: AlertSeverity::Warning,
        score: 75,
        oi_state: OiState::Healthy,
        reasons: vec!["10m window down with 5m confirmation".into()],
        alpha_decision: None,
        alpha_candidates: Vec::new(),
        alpha_window_event: None,
        alpha_triggered_now: Vec::new(),
        market_structure_context: Some(crate::market_structure::MarketStructureContext {
            setup_type: crate::market_structure::SetupType::UpperSweepFailureShort,
            phase: crate::market_structure::MarketStructurePhase::ObserveTrigger,
            trigger_level: Some(63_857.50),
            confirmation_level: Some(63_825.62),
            entry_zone: Some(crate::market_structure::PriceZone {
                low: 63_761.85,
                high: 63_857.50,
            }),
            invalidation_level: Some(63_908.51),
            first_target: Some(63_730.00),
            safety_buffer_grade: crate::market_structure::SafetyBufferGrade::C,
            liquidity_reason: "候选位置：关键位未完成成交/盘口确认，只生成计划，不开放执行"
                .to_string(),
            execution_allowed: false,
        }),
        liquidity_context: None,
        features: FeatureSnapshot::default(),
    });

    assert!(text.contains("交易模板=上扫失败做空 | 安全垫=C | 执行=false"));
    assert!(text.contains("卡点=安全垫不足"));
    assert!(!text.contains("卡点=候选计划，等待成交/盘口确认"));
}

#[test]
fn scan_decision_cn_displays_a_minus_label_and_key_levels() {
    let text = format_legacy_decision_cn_for_test(&MarketDecision {
        ts: 1,
        window_start: 0,
        scan_minute: 0,
        data_health: DataHealth::Ready,
        grade: MarketGrade::AMinus,
        state: MarketState::TrendUp,
        direction: MarketDirection::Long,
        advice: MarketAdvice::SmallSize,
        severity: AlertSeverity::Info,
        score: 75,
        oi_state: OiState::Healthy,
        reasons: vec!["A- 小仓试探；等待执行确认".into()],
        alpha_decision: None,
        alpha_candidates: Vec::new(),
        alpha_window_event: None,
        alpha_triggered_now: Vec::new(),
        market_structure_context: Some(crate::market_structure::MarketStructureContext {
            setup_type: crate::market_structure::SetupType::None,
            phase: crate::market_structure::MarketStructurePhase::ObserveTrigger,
            trigger_level: Some(64_450.10),
            confirmation_level: None,
            entry_zone: None,
            invalidation_level: None,
            first_target: None,
            safety_buffer_grade: crate::market_structure::SafetyBufferGrade::C,
            liquidity_reason: "关键位未完成确认，触发只观察".to_string(),
            execution_allowed: false,
        }),
        liquidity_context: None,
        features: FeatureSnapshot::default(),
    });

    assert!(text.contains("等级=A-"));
    assert!(text.contains("卡点=只到触发位，确认位/开仓区未形成"));
    assert!(text.contains("观察位置：触发位=64450.10"));
    assert!(text.contains("执行位置=未生成"));
    assert!(!text.contains("交易位置：触发位=64450.10"));
    assert!(text.contains("执行=false"));
}

#[test]
fn scan_decision_cn_marks_unformed_b_grade_levels_explicitly() {
    let text = format_legacy_decision_cn_for_test(&MarketDecision {
        ts: 1,
        window_start: 0,
        scan_minute: 5,
        data_health: DataHealth::Ready,
        grade: MarketGrade::B,
        state: MarketState::TrendDown,
        direction: MarketDirection::Short,
        advice: MarketAdvice::NoTrade,
        severity: AlertSeverity::Warning,
        score: 60,
        oi_state: OiState::Healthy,
        reasons: vec!["fakeout rate is high".into()],
        alpha_decision: None,
        alpha_candidates: Vec::new(),
        alpha_window_event: None,
        alpha_triggered_now: Vec::new(),
        market_structure_context: Some(crate::market_structure::MarketStructureContext {
            setup_type: crate::market_structure::SetupType::None,
            phase: crate::market_structure::MarketStructurePhase::ObserveTrigger,
            trigger_level: Some(63_594.90),
            confirmation_level: None,
            entry_zone: None,
            invalidation_level: None,
            first_target: None,
            safety_buffer_grade: crate::market_structure::SafetyBufferGrade::C,
            liquidity_reason: "关键位未完成确认，触发只观察".to_string(),
            execution_allowed: false,
        }),
        liquidity_context: None,
        features: FeatureSnapshot::default(),
    });

    assert!(text.contains("观察位置：触发位=63594.90"));
    assert!(text.contains("执行位置=未生成"));
    assert!(!text.contains("交易位置：触发位=63594.90"));
    assert!(text.contains("卡点=只到触发位，确认位/开仓区未形成"));
    assert!(text.contains("确认位=等待确认"));
    assert!(text.contains("开仓区=未开放"));
    assert!(text.contains("失效位=未形成"));
    assert!(text.contains("第一目标=未形成"));
}

#[test]
fn realtime_alpha_display_hides_legacy_candidate_positions_when_alpha_misses() {
    let mut decision = b_grade_decision();
    decision.market_structure_context = Some(crate::market_structure::MarketStructureContext {
        setup_type: crate::market_structure::SetupType::LowerSweepFailureLong,
        phase: crate::market_structure::MarketStructurePhase::ObserveTrigger,
        trigger_level: Some(64_502.90),
        confirmation_level: Some(64_535.15),
        entry_zone: Some(crate::market_structure::PriceZone {
            low: 64_502.90,
            high: 64_599.66,
        }),
        invalidation_level: Some(64_451.30),
        first_target: Some(64_577.00),
        safety_buffer_grade: crate::market_structure::SafetyBufferGrade::C,
        liquidity_reason: "候选位置：关键位未完成成交/盘口确认，只生成计划，不开放执行".to_string(),
        execution_allowed: false,
    });
    decision.liquidity_context = Some(high_confidence_liquidity_snapshot_with_entry());

    let text = format_scan_decision_cn(&decision);

    assert!(text.contains("[实时观察]"));
    assert!(text.contains("Alpha未命中"));
    assert!(text.contains("行情噪音存在，持续过滤中"));
    assert!(!text.contains("背景评分="));
    assert!(!text.contains("旧结构="));
    assert!(!text.contains("盘口诊断="));
    assert!(!text.contains("候选位置：触发位="));
    assert!(!text.contains("交易模板="));
    assert!(!text.contains("开仓区=64502.90-64599.66"));
}

#[test]
fn concise_error_strips_rustls_documentation_urls() {
    let err = anyhow::anyhow!(
        "websocket read failed: IO error: peer closed connection: https://docs.rs/rustls/latest/rustls/manual"
    );

    let text = concise_error(&err);

    assert!(text.contains("websocket read failed"));
    assert!(!text.contains("https://docs.rs"));
}

#[test]
fn concise_error_keeps_underlying_connection_cause() {
    let err = anyhow::anyhow!("connection refused")
        .context("transport error")
        .context("failed to connect websocket");

    let text = concise_error(&err);

    assert!(text.contains("failed to connect websocket"));
    assert!(text.contains("transport error"));
    assert!(text.contains("connection refused"));
}
