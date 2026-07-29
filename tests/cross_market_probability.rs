use trading_system::{
    alpha::{
        ConsensusCalibrationConfig, ConsensusCalibrationObservation, CrossMarketAction,
        CrossMarketInput, CrossMarketState, CrossMarketThresholds, DirectionalContractQuote,
        FairProbabilityContext, FairProbabilityEstimatorConfig, FusedResearchGuidanceInput,
        OrderBookEvidence, ProbabilityEstimate, ProbabilityQuality, ProbabilityRelationshipState,
        SettledProbabilityObservation, TargetProbabilityKind, TargetProbabilityPoint,
        build_raw_ten_minute_consensus, calibrate_market_consensus, estimate_fair_probability,
        evaluate_cross_market_probability, evaluate_fused_research_guidance,
        normalize_binary_probability,
    },
    event_contract::EventContractPayoff,
    types::MarketDirection,
};

fn fused_input(
    poly: f64,
    binance: f64,
    fused: f64,
    lower: f64,
    upper: f64,
) -> FusedResearchGuidanceInput {
    FusedResearchGuidanceInput {
        poly_up_probability: Some(poly),
        binance_up_probability: Some(binance),
        fused_up_probability: Some(fused),
        fused_ci_lower: Some(lower),
        fused_ci_upper: Some(upper),
        posterior_ready: true,
        poly_probability_change: Some(0.0),
        binance_probability_change: Some(0.0),
        divergence_reversal_supported: false,
        poly_model_version: Some("poly-v1".into()),
        binance_model_version: Some("binance-v1".into()),
        fusion_model_version: Some("fusion-v1".into()),
    }
}

#[test]
fn fused_guidance_uses_fixed_event_break_even_and_confidence_bound() {
    let up = evaluate_fused_research_guidance(&fused_input(0.70, 0.65, 0.65, 0.60, 0.70));
    assert_eq!(up.state, ProbabilityRelationshipState::ConsensusUp);
    assert_eq!(up.action, CrossMarketAction::Long);
    assert!(up.point_expectancy_r > 0.0);
    assert!(up.confidence_bound_expectancy_r.unwrap() > 0.0);

    let down = evaluate_fused_research_guidance(&fused_input(0.30, 0.35, 0.35, 0.30, 0.40));
    assert_eq!(down.state, ProbabilityRelationshipState::ConsensusDown);
    assert_eq!(down.action, CrossMarketAction::Short);
    assert!(down.point_expectancy_r > 0.0);
    assert!(down.confidence_bound_expectancy_r.unwrap() > 0.0);

    let uncertain = evaluate_fused_research_guidance(&fused_input(0.70, 0.65, 0.60, 0.50, 0.70));
    assert_eq!(uncertain.action, CrossMarketAction::NoTrade);
    assert!(
        uncertain
            .blockers
            .contains(&"confidence_interval_crosses_break_even".to_string())
    );
}

#[test]
fn fused_guidance_classifies_lead_lag_divergence_and_unavailable_states() {
    let mut poly_leading = fused_input(0.70, 0.62, 0.65, 0.60, 0.70);
    poly_leading.poly_probability_change = Some(0.12);
    poly_leading.binance_probability_change = Some(0.03);
    assert_eq!(
        evaluate_fused_research_guidance(&poly_leading).state,
        ProbabilityRelationshipState::PolyLeading
    );

    let mut binance_leading = fused_input(0.62, 0.70, 0.65, 0.60, 0.70);
    binance_leading.poly_probability_change = Some(0.02);
    binance_leading.binance_probability_change = Some(0.11);
    assert_eq!(
        evaluate_fused_research_guidance(&binance_leading).state,
        ProbabilityRelationshipState::BinanceLeading
    );

    let mut reversal = fused_input(0.85, 0.30, 0.35, 0.30, 0.40);
    reversal.divergence_reversal_supported = true;
    assert_eq!(
        evaluate_fused_research_guidance(&reversal).state,
        ProbabilityRelationshipState::DivergenceReversal
    );

    let conflict = fused_input(0.75, 0.35, 0.50, 0.40, 0.60);
    let conflict = evaluate_fused_research_guidance(&conflict);
    assert_eq!(conflict.state, ProbabilityRelationshipState::ConflictNoEdge);
    assert_eq!(conflict.action, CrossMarketAction::NoTrade);

    let mut unavailable = fused_input(0.90, 0.20, 0.70, 0.65, 0.75);
    unavailable.posterior_ready = false;
    unavailable.fused_up_probability = None;
    let unavailable = evaluate_fused_research_guidance(&unavailable);
    assert_eq!(unavailable.state, ProbabilityRelationshipState::Unavailable);
    assert_eq!(unavailable.action, CrossMarketAction::NoTrade);
}

#[test]
fn fused_guidance_is_research_only_even_when_confident() {
    let guidance = evaluate_fused_research_guidance(&fused_input(0.75, 0.70, 0.70, 0.65, 0.75));

    assert!(!guidance.paper_eligible);
    assert!(!guidance.live_eligible);
    assert_eq!(guidance.poly_model_version.as_deref(), Some("poly-v1"));
    assert_eq!(
        guidance.binance_model_version.as_deref(),
        Some("binance-v1")
    );
    assert_eq!(guidance.fusion_model_version.as_deref(), Some("fusion-v1"));
}

#[test]
fn event_contract_break_even_is_exactly_one_over_one_point_eight() {
    assert!((EventContractPayoff::standard().break_even_probability() - 1.0 / 1.8).abs() < 1e-12);
}

fn ready_estimate(up_probability: f64) -> ProbabilityEstimate {
    ProbabilityEstimate {
        up_probability,
        independent_samples: 120,
        effective_samples: 86.0,
        ready: true,
        backoff_level: "flow_cvd_depth".into(),
    }
}

fn good_quality() -> ProbabilityQuality {
    ProbabilityQuality {
        fresh: true,
        horizon_aligned: true,
        binary_closed: true,
        spread_acceptable: true,
        near_expiry_locked: false,
    }
}

fn confirming_book(direction: MarketDirection) -> OrderBookEvidence {
    OrderBookEvidence {
        execution_grade: true,
        direction,
        persistent: true,
        absorption: false,
        late_chase: false,
        price_change_bps: match direction {
            MarketDirection::Long => 4.0,
            MarketDirection::Short => -4.0,
            MarketDirection::Range => 0.0,
        },
    }
}

fn input(
    market_up_probability: f64,
    fair_up_probability: f64,
    book_direction: MarketDirection,
) -> CrossMarketInput {
    CrossMarketInput {
        market_up_probability,
        market_calibration_ready: true,
        market_probability_change_10s: Some(0.0),
        market_probability_change_30s: Some(0.0),
        probability_quality: good_quality(),
        fair_probability: ready_estimate(fair_up_probability),
        order_book: confirming_book(book_direction),
    }
}

fn observation(
    cluster: usize,
    settled_ts_ms: i64,
    up_win: bool,
    alpha_rule_id: &str,
    flow_state: &str,
) -> SettledProbabilityObservation {
    SettledProbabilityObservation {
        event_cluster_id: format!("cluster-{cluster}"),
        signal_ts_ms: settled_ts_ms - 600_000,
        settled_ts_ms,
        up_win,
        alpha_rule_id: alpha_rule_id.into(),
        flow_state: flow_state.into(),
        cvd_trend: "Up".into(),
        depth_pressure: "BuyStrengthening".into(),
        vp_position: "NearPoc".into(),
        market_regime: "TrendUp".into(),
    }
}

fn fair_context() -> FairProbabilityContext {
    FairProbabilityContext {
        alpha_rule_id: "R2L-HQ-PB-DEEP".into(),
        flow_state: "ValidContinuation".into(),
        cvd_trend: "Up".into(),
        depth_pressure: "BuyStrengthening".into(),
        vp_position: "NearPoc".into(),
        market_regime: "TrendUp".into(),
    }
}

#[test]
fn normalizes_binary_midpoints_before_using_them_as_consensus() {
    let normalized = normalize_binary_probability(0.67, 0.31).expect("valid pair");
    assert!((normalized - 0.683_673_469).abs() < 1e-9);
    assert!(normalize_binary_probability(0.0, 0.0).is_none());
    assert!(normalize_binary_probability(f64::NAN, 0.4).is_none());
}

#[test]
fn fixed_payoff_break_even_is_not_replaced_by_market_disagreement() {
    let payoff = EventContractPayoff::standard();
    assert!((payoff.expectancy_r(0.35) - (-0.37)).abs() < 1e-9);
    assert!((payoff.expectancy_r(5.0 / 9.0)).abs() < 1e-9);
}

#[test]
fn returns_calibrating_when_internal_history_is_not_ready() {
    let mut case = input(0.62, 0.70, MarketDirection::Long);
    case.fair_probability.ready = false;
    case.fair_probability.independent_samples = 12;

    let decision = evaluate_cross_market_probability(&case, CrossMarketThresholds::default());

    assert_eq!(decision.state, CrossMarketState::Calibrating);
    assert_eq!(decision.action, CrossMarketAction::NoTrade);
    assert!(
        decision
            .blockers
            .iter()
            .any(|value| value == "fair_probability_not_ready")
    );
}

#[test]
fn returns_calibrating_when_external_ten_minute_mapping_is_not_ready() {
    let mut case = input(0.62, 0.70, MarketDirection::Long);
    case.market_calibration_ready = false;

    let decision = evaluate_cross_market_probability(&case, CrossMarketThresholds::default());

    assert_eq!(decision.state, CrossMarketState::Calibrating);
    assert_eq!(decision.action, CrossMarketAction::NoTrade);
    assert!(
        decision
            .blockers
            .iter()
            .any(|value| value == "market_probability_not_calibrated")
    );
}

#[test]
fn follows_consensus_only_when_fair_edge_and_book_confirm() {
    let case = input(0.64, 0.72, MarketDirection::Long);

    let decision = evaluate_cross_market_probability(&case, CrossMarketThresholds::default());

    assert_eq!(decision.state, CrossMarketState::ConsensusFollow);
    assert_eq!(decision.action, CrossMarketAction::Long);
    assert_eq!(decision.direction, Some(MarketDirection::Long));
    assert!((decision.edge - 0.08).abs() < 1e-9);
    assert!((decision.expectancy_r - 0.296).abs() < 1e-9);
}

#[test]
fn extreme_consensus_and_single_divergence_is_watch_not_automatic_reverse() {
    let mut case = input(0.99, 0.43, MarketDirection::Short);
    case.order_book.persistent = false;
    case.market_probability_change_10s = Some(-0.01);
    case.market_probability_change_30s = Some(-0.02);

    let decision = evaluate_cross_market_probability(&case, CrossMarketThresholds::default());

    assert_eq!(decision.state, CrossMarketState::DivergenceWatch);
    assert_eq!(decision.action, CrossMarketAction::NoTrade);
}

#[test]
fn confirms_contrarian_only_after_probability_and_book_reverse_persistently() {
    let mut case = input(0.99, 0.34, MarketDirection::Short);
    case.market_probability_change_10s = Some(-0.03);
    case.market_probability_change_30s = Some(-0.08);

    let decision = evaluate_cross_market_probability(&case, CrossMarketThresholds::default());

    assert_eq!(decision.state, CrossMarketState::ContrarianConfirmed);
    assert_eq!(decision.action, CrossMarketAction::Short);
    assert_eq!(decision.direction, Some(MarketDirection::Short));
    assert!((decision.directional_market_probability - 0.01).abs() < 1e-9);
    assert!((decision.directional_fair_probability - 0.66).abs() < 1e-9);
    assert!((decision.expectancy_r - 0.188).abs() < 1e-9);
}

#[test]
fn blocks_contrarian_when_contract_is_locked_or_flow_is_absorbed() {
    let mut locked = input(0.99, 0.34, MarketDirection::Short);
    locked.market_probability_change_10s = Some(-0.03);
    locked.market_probability_change_30s = Some(-0.08);
    locked.probability_quality.near_expiry_locked = true;
    let locked_decision =
        evaluate_cross_market_probability(&locked, CrossMarketThresholds::default());
    assert_eq!(locked_decision.state, CrossMarketState::NoTrade);
    assert_eq!(locked_decision.action, CrossMarketAction::NoTrade);

    let mut absorbed = input(0.99, 0.34, MarketDirection::Short);
    absorbed.market_probability_change_10s = Some(-0.03);
    absorbed.market_probability_change_30s = Some(-0.08);
    absorbed.order_book.absorption = true;
    let absorbed_decision =
        evaluate_cross_market_probability(&absorbed, CrossMarketThresholds::default());
    assert_eq!(absorbed_decision.state, CrossMarketState::DivergenceWatch);
    assert_eq!(absorbed_decision.action, CrossMarketAction::NoTrade);
}

#[test]
fn rejects_stale_probability_or_non_execution_grade_book() {
    let mut stale = input(0.64, 0.72, MarketDirection::Long);
    stale.probability_quality.fresh = false;
    assert_eq!(
        evaluate_cross_market_probability(&stale, CrossMarketThresholds::default()).state,
        CrossMarketState::NoTrade
    );

    let mut degraded = input(0.64, 0.72, MarketDirection::Long);
    degraded.order_book.execution_grade = false;
    assert_eq!(
        evaluate_cross_market_probability(&degraded, CrossMarketThresholds::default()).state,
        CrossMarketState::NoTrade
    );
}

#[test]
fn estimator_excludes_outcomes_not_settled_before_decision_time() {
    let mut records = Vec::new();
    for index in 0..20 {
        records.push(observation(
            index,
            1_000_000 + index as i64,
            index < 12,
            "R2L-HQ-PB-DEEP",
            "ValidContinuation",
        ));
    }
    for index in 20..40 {
        records.push(observation(
            index,
            2_000_000 + index as i64,
            true,
            "R2L-HQ-PB-DEEP",
            "ValidContinuation",
        ));
    }

    let estimate = estimate_fair_probability(
        &records,
        &fair_context(),
        1_500_000,
        FairProbabilityEstimatorConfig {
            min_independent_samples: 10,
            prior_strength: 0.0,
        },
    );

    assert!(estimate.ready);
    assert_eq!(estimate.independent_samples, 20);
    assert!((estimate.up_probability - 0.60).abs() < 1e-9);
}

#[test]
fn estimator_deduplicates_event_clusters_and_backs_off_from_sparse_exact_group() {
    let mut records = Vec::new();
    records.push(observation(
        0,
        1_000,
        true,
        "R2L-HQ-PB-DEEP",
        "ValidContinuation",
    ));
    records.push(observation(
        0,
        1_001,
        true,
        "R2L-HQ-PB-DEEP",
        "ValidContinuation",
    ));
    for index in 1..31 {
        let mut row = observation(
            index,
            2_000 + index as i64,
            index <= 18,
            "R2L-HQ-PB-DEEP",
            "ValidContinuation",
        );
        row.vp_position = "Other".into();
        row.market_regime = "Range".into();
        records.push(row);
    }

    let estimate = estimate_fair_probability(
        &records,
        &fair_context(),
        10_000,
        FairProbabilityEstimatorConfig {
            min_independent_samples: 20,
            prior_strength: 4.0,
        },
    );

    assert!(estimate.ready);
    assert_eq!(estimate.independent_samples, 31);
    assert_eq!(estimate.backoff_level, "alpha_flow_cvd_depth");
    assert!(estimate.up_probability > 0.55 && estimate.up_probability < 0.65);
}

#[test]
fn estimator_shrinks_single_perfect_match_away_from_one_hundred_percent() {
    let mut records = vec![observation(
        0,
        1_000,
        true,
        "R2L-HQ-PB-DEEP",
        "ValidContinuation",
    )];
    for index in 1..21 {
        records.push(observation(
            index,
            1_000 + index as i64,
            index % 2 == 0,
            "OTHER",
            "Mixed",
        ));
    }

    let estimate = estimate_fair_probability(
        &records,
        &fair_context(),
        10_000,
        FairProbabilityEstimatorConfig {
            min_independent_samples: 1,
            prior_strength: 8.0,
        },
    );

    assert!(estimate.ready);
    assert_eq!(estimate.independent_samples, 1);
    assert_eq!(estimate.backoff_level, "exact");
    assert!(estimate.up_probability > 0.50 && estimate.up_probability < 0.60);
}

#[test]
fn consensus_normalizes_and_time_weights_five_and_fifteen_minute_pairs() {
    let quotes = vec![
        DirectionalContractQuote {
            horizon_secs: 300,
            remaining_secs: 240,
            up_probability: 0.68,
            down_probability: 0.30,
            probability_change_10s: Some(0.02),
            probability_change_30s: Some(0.04),
            fresh: true,
            spread: 0.02,
        },
        DirectionalContractQuote {
            horizon_secs: 900,
            remaining_secs: 720,
            up_probability: 0.59,
            down_probability: 0.39,
            probability_change_10s: Some(0.01),
            probability_change_30s: Some(0.02),
            fresh: true,
            spread: 0.01,
        },
    ];

    let consensus =
        build_raw_ten_minute_consensus(&quotes, &[], 63_500.0, 0.05).expect("aligned consensus");

    assert!(consensus.raw_up_probability > 0.60);
    assert!(consensus.raw_up_probability < 0.70);
    assert!(consensus.probability_change_10s.expect("10s") > 0.0);
    assert!(consensus.quality.fresh);
    assert!(consensus.quality.horizon_aligned);
}

#[test]
fn consensus_ignores_stale_or_wide_directional_contracts() {
    let quotes = vec![DirectionalContractQuote {
        horizon_secs: 300,
        remaining_secs: 240,
        up_probability: 0.90,
        down_probability: 0.10,
        probability_change_10s: None,
        probability_change_30s: None,
        fresh: false,
        spread: 0.01,
    }];
    assert!(build_raw_ten_minute_consensus(&quotes, &[], 63_500.0, 0.05).is_none());

    let mut wide = quotes[0].clone();
    wide.fresh = true;
    wide.spread = 0.20;
    assert!(build_raw_ten_minute_consensus(&[wide], &[], 63_500.0, 0.05).is_none());
}

#[test]
fn consensus_keeps_terminal_and_touch_target_ladders_separate() {
    let quotes = vec![DirectionalContractQuote {
        horizon_secs: 900,
        remaining_secs: 700,
        up_probability: 0.60,
        down_probability: 0.40,
        probability_change_10s: Some(0.0),
        probability_change_30s: Some(0.0),
        fresh: true,
        spread: 0.01,
    }];
    let targets = vec![
        TargetProbabilityPoint {
            kind: TargetProbabilityKind::TerminalAbove,
            strike_price: 64_000.0,
            yes_probability: 0.48,
            remaining_secs: 620,
        },
        TargetProbabilityPoint {
            kind: TargetProbabilityKind::TerminalAbove,
            strike_price: 64_500.0,
            yes_probability: 0.20,
            remaining_secs: 620,
        },
        TargetProbabilityPoint {
            kind: TargetProbabilityKind::Touch,
            strike_price: 65_000.0,
            yes_probability: 0.27,
            remaining_secs: 620,
        },
    ];

    let consensus =
        build_raw_ten_minute_consensus(&quotes, &targets, 63_500.0, 0.05).expect("consensus");

    assert_eq!(consensus.terminal_targets.len(), 2);
    assert_eq!(consensus.touch_targets.len(), 1);
    assert!(consensus.terminal_ladder_monotone);
    assert_eq!(consensus.nearest_upper_target_probability, Some(0.48));
}

#[test]
fn consensus_flags_non_monotone_terminal_ladder() {
    let quotes = vec![DirectionalContractQuote {
        horizon_secs: 900,
        remaining_secs: 700,
        up_probability: 0.60,
        down_probability: 0.40,
        probability_change_10s: None,
        probability_change_30s: None,
        fresh: true,
        spread: 0.01,
    }];
    let targets = vec![
        TargetProbabilityPoint {
            kind: TargetProbabilityKind::TerminalAbove,
            strike_price: 64_000.0,
            yes_probability: 0.40,
            remaining_secs: 620,
        },
        TargetProbabilityPoint {
            kind: TargetProbabilityKind::TerminalAbove,
            strike_price: 64_500.0,
            yes_probability: 0.55,
            remaining_secs: 620,
        },
    ];

    let consensus =
        build_raw_ten_minute_consensus(&quotes, &targets, 63_500.0, 0.05).expect("consensus");
    assert!(!consensus.terminal_ladder_monotone);
}

#[test]
fn consensus_calibration_uses_only_prior_settled_independent_clusters() {
    let mut observations = Vec::new();
    for index in 0..30 {
        observations.push(ConsensusCalibrationObservation {
            event_cluster_id: format!("prior-{index}"),
            settled_ts_ms: 1_000 + index as i64,
            raw_up_probability: 0.68,
            up_win: index < 18,
        });
    }
    for index in 0..20 {
        observations.push(ConsensusCalibrationObservation {
            event_cluster_id: format!("future-{index}"),
            settled_ts_ms: 20_000 + index as i64,
            raw_up_probability: 0.68,
            up_win: true,
        });
    }

    let estimate = calibrate_market_consensus(
        0.68,
        &observations,
        10_000,
        ConsensusCalibrationConfig {
            min_independent_samples: 20,
            probability_bin_width: 0.10,
            prior_strength: 5.0,
        },
    );

    assert!(estimate.ready);
    assert_eq!(estimate.independent_samples, 30);
    assert!(estimate.calibrated_up_probability > 0.60);
    assert!(estimate.calibrated_up_probability < 0.68);
}
