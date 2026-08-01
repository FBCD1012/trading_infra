use trading_system::{
    alpha::{
        CrossMarketAction, FusedResearchGuidanceInput, PolyMarkovObservation,
        ProbabilityRelationshipState, evaluate_fused_research_guidance, project_poly_path,
    },
    features::poly_two_leg_time::{SamplePhase, TwoLegTimeProtocol},
    research::{
        cross_market_fusion_training::{
            POLY_TIME_PROTOCOL_VERSION, train_cross_market_model_suite,
        },
        poly_two_leg_report::PolyTwoLegReportRow,
    },
};

fn calibration_rows() -> Vec<PolyTwoLegReportRow> {
    (0..12)
        .flat_map(|event_index| {
            let event_start_ms = event_index * 600_000;
            let up_win = event_index % 3 == 0;
            [("M0", 0), ("M3", 180_000), ("M5", 300_000), ("M8", 480_000)]
                .into_iter()
                .map(move |(phase, offset)| {
                    let mut row = PolyTwoLegReportRow::from_complete_event(
                        &format!("event-{event_index}"),
                        phase,
                        event_start_ms + offset,
                        up_win,
                        if up_win { 0.72 } else { 0.28 },
                        if up_win { 0.62 } else { 0.38 },
                        if up_win { 0.75 } else { 0.25 },
                    );
                    row.target_markout_ms = event_start_ms + 600_000;
                    row.z_to_strike = Some(if up_win { 0.6 } else { -0.6 });
                    row.active_leg_up_probability = Some(if up_win { 0.72 } else { 0.28 });
                    row
                })
        })
        .collect()
}

#[test]
fn sequential_five_minute_path_is_not_naive_binary_multiplication() {
    let suite = train_cross_market_model_suite(&calibration_rows(), 0.70).unwrap();
    let projected = project_poly_path(
        &suite.markov,
        &PolyMarkovObservation {
            observation_id: "future-m0".into(),
            sample_time_ms: 20 * 600_000,
            phase: SamplePhase::M0,
            z_to_strike: -0.6,
            remaining_volatility_bps: 25.0,
            leg_up_probability: 0.20,
        },
        POLY_TIME_PROTOCOL_VERSION,
    );
    let naive_both_legs_up = 0.20 * 0.60;

    assert!(projected.ready);
    assert!(
        (projected.up_probability.unwrap() - naive_both_legs_up).abs() > 0.01,
        "a terminal ten-minute probability must not equal P(C1 up)*P(C2 up)"
    );
}

#[test]
fn phase_clock_never_exposes_second_leg_before_m5() {
    let protocol = TwoLegTimeProtocol::for_window_start(0);

    assert_eq!(protocol.phase_at(299_999), None);
    assert!(!protocol.second_leg.contains(299_999));
    assert_eq!(protocol.phase_at(300_000), Some(SamplePhase::M5));
    assert!(protocol.second_leg.contains(300_000));
}

#[test]
fn lead_lag_and_divergence_remain_research_only() {
    let leading = evaluate_fused_research_guidance(&FusedResearchGuidanceInput {
        poly_up_probability: Some(0.72),
        binance_up_probability: Some(0.60),
        fused_up_probability: Some(0.70),
        fused_ci_lower: Some(0.60),
        fused_ci_upper: Some(0.78),
        posterior_ready: true,
        poly_probability_change: Some(0.12),
        binance_probability_change: Some(0.02),
        divergence_reversal_supported: false,
        poly_model_version: Some("poly-v1".into()),
        binance_model_version: Some("binance-v1".into()),
        fusion_model_version: Some("fusion-v1".into()),
    });
    assert_eq!(leading.state, ProbabilityRelationshipState::PolyLeading);
    assert_eq!(leading.action, CrossMarketAction::Long);
    assert!(!leading.paper_eligible);
    assert!(!leading.live_eligible);

    let divergence = evaluate_fused_research_guidance(&FusedResearchGuidanceInput {
        poly_up_probability: Some(0.90),
        binance_up_probability: Some(0.35),
        fused_up_probability: Some(0.40),
        fused_ci_lower: Some(0.32),
        fused_ci_upper: Some(0.43),
        posterior_ready: true,
        poly_probability_change: Some(-0.08),
        binance_probability_change: Some(-0.04),
        divergence_reversal_supported: true,
        poly_model_version: None,
        binance_model_version: None,
        fusion_model_version: None,
    });
    assert_eq!(
        divergence.state,
        ProbabilityRelationshipState::DivergenceReversal
    );
    assert_eq!(divergence.action, CrossMarketAction::Short);
    assert!(!divergence.paper_eligible);
    assert!(!divergence.live_eligible);
}
