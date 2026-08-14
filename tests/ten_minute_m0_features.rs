use trading_system::{
    alpha::{
        TenMinuteCrossMarketFeaturesV1, TenMinuteOrderBookFeaturesV1, TenMinutePricingContextV1,
    },
    features::ten_minute_m0_probability::{
        M0_INTERNAL_FEATURE_NAMES, M0_POLY_FEATURE_NAMES, M0InternalFeature, PolyEligibility,
        build_m0_internal_input, build_m0_poly_input,
    },
    types::TenMinuteBaseFeaturesV1,
};

const WINDOW_START_MS: i64 = 1_800_000_000_000;

fn context() -> TenMinutePricingContextV1 {
    let mut base = TenMinuteBaseFeaturesV1::default();
    base.generated_at_ms = WINDOW_START_MS;
    base.ready = true;
    base.blockers.clear();
    base.window_start_ms = WINDOW_START_MS;
    base.target_settlement_ms = WINDOW_START_MS + 600_000;
    base.remaining_secs = 600;
    base.distance_to_strike_bps = Some(1.5);
    base.z_to_strike = Some(0.2);
    base.remaining_volatility_bps = Some(8.0);
    base.return_60s_bps = Some(1.0);

    let mut order_book = TenMinuteOrderBookFeaturesV1::default();
    order_book.generated_at_ms = WINDOW_START_MS;
    order_book.ready = true;
    order_book.execution_grade = true;
    order_book.blockers.clear();
    order_book.microprice_offset_bps = Some(0.3);
    order_book.absorption_score = None;
    order_book.refill_score = None;

    let mut cross_market = TenMinuteCrossMarketFeaturesV1::default();
    cross_market.generated_at_ms = WINDOW_START_MS;
    cross_market.ready = true;
    cross_market.blockers.clear();
    cross_market.source_market_key = "btc-updown-10m".to_string();
    cross_market.source_contract_horizon_secs = Some(600);
    cross_market.source_contract_start_time_ms = Some(WINDOW_START_MS);
    cross_market.source_contract_end_time_ms = Some(WINDOW_START_MS + 600_000);
    cross_market.window_start_alignment_ms = Some(0);
    cross_market.settlement_alignment_ms = Some(0);
    cross_market.market_up_probability = Some(0.61);
    cross_market.probability_change_10s = Some(0.01);
    cross_market.probability_change_30s = Some(0.03);
    cross_market.spread = None;
    cross_market.quote_age_ms = Some(500);

    TenMinutePricingContextV1 {
        schema_version: "ten_minute_pricing_context.v1".to_string(),
        generated_at_ms: WINDOW_START_MS,
        base,
        order_book,
        cross_market,
    }
}

#[test]
fn fixed_allowlists_exclude_future_path_and_settlement_fields() {
    for forbidden in [
        "mfe_bps",
        "mae_bps",
        "strike_cross_count",
        "settlement_price",
        "outcome",
        "up_win",
    ] {
        assert!(!M0_INTERNAL_FEATURE_NAMES.contains(&forbidden));
        assert!(!M0_POLY_FEATURE_NAMES.contains(&forbidden));
    }
    assert!(M0_INTERNAL_FEATURE_NAMES.contains(&"cancel_execute_imbalance"));
    assert!(M0_POLY_FEATURE_NAMES.contains(&"market_up_probability"));
    assert!(M0_POLY_FEATURE_NAMES.contains(&"quote_age_ms"));
}

#[test]
fn internal_input_preserves_missing_optional_behavior_instead_of_zero() {
    let input = build_m0_internal_input(&context()).expect("internal M0 input");

    assert_eq!(input.numeric(M0InternalFeature::AbsorptionScore), None);
    assert_eq!(input.numeric(M0InternalFeature::RefillScore), None);
    assert_eq!(
        input.numeric(M0InternalFeature::MicropriceOffsetBps),
        Some(0.3)
    );
}

#[test]
fn poly_input_accepts_aligned_probability_even_when_spread_is_missing() {
    let eligibility = build_m0_poly_input(&context(), 2_000).expect("valid configuration");

    let PolyEligibility::Available(input) = eligibility else {
        panic!("aligned fresh quote should be available");
    };
    assert_eq!(input.market_up_probability, 0.61);
    assert_eq!(input.spread, None);
    assert_eq!(input.quote_age_ms, 500);
}

#[test]
fn poly_input_reports_stale_and_contract_misalignment_separately() {
    let mut stale = context();
    stale.cross_market.quote_age_ms = Some(2_001);
    let PolyEligibility::Unavailable { blockers } =
        build_m0_poly_input(&stale, 2_000).expect("valid configuration")
    else {
        panic!("stale quote must be unavailable");
    };
    assert!(blockers.iter().any(|value| value == "poly_quote_stale"));

    let mut misaligned = context();
    misaligned.cross_market.source_contract_end_time_ms = Some(WINDOW_START_MS + 300_000);
    let PolyEligibility::Unavailable { blockers } =
        build_m0_poly_input(&misaligned, 2_000).expect("valid configuration")
    else {
        panic!("wrong contract clock must be unavailable");
    };
    assert!(
        blockers
            .iter()
            .any(|value| value == "poly_contract_misaligned")
    );
}

#[test]
fn internal_input_requires_ready_execution_grade_order_book() {
    let mut unavailable = context();
    unavailable.order_book.execution_grade = false;

    let error = build_m0_internal_input(&unavailable)
        .expect_err("non-execution-grade order book must fail closed");

    assert!(error.to_string().contains("order_book_not_ready"));
}
