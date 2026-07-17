use trading_system::{
    alpha::{
        CrossMarketAction, CrossMarketInput, CrossMarketState, CrossMarketThresholds,
        FairProbabilityContext, FairProbabilityEstimatorConfig, OrderBookEvidence,
        ProbabilityEstimate, ProbabilityQuality, SettledProbabilityObservation,
        estimate_fair_probability, evaluate_cross_market_probability,
        normalize_binary_probability,
    },
    event_contract::EventContractPayoff,
    types::MarketDirection,
};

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
    assert!(decision.blockers.iter().any(|value| value == "fair_probability_not_ready"));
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
