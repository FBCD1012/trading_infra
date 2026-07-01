use trading_system::{
    research::microstructure::{
        HistoricalMicrostructureCache, HistoricalMicrostructureMinute, MicrostructureSourceCoverage,
    },
    research::staircase_transition::{
        ChronologicalRange, StaircaseLifecycleState, StaircaseTransitionDetector,
        StaircaseTransitionInput, TransitionTouchOutcome, factor_slope_per_minute,
        label_transition_event, training_quartiles,
    },
    types::{Candle, MarketDirection, StaircasePhase},
};

fn micro(ts: i64, cvd: f64, oi: f64, depth: f64) -> HistoricalMicrostructureMinute {
    let total = 20.0;
    HistoricalMicrostructureMinute {
        ts,
        taker_buy_base: (total + cvd) / 2.0,
        taker_sell_base: (total - cvd) / 2.0,
        cvd_delta_base: cvd,
        open_interest: Some(oi),
        open_interest_change: Some(0.0),
        long_liquidation_10m_usdt: None,
        short_liquidation_10m_usdt: None,
        liquidation_events_10m: None,
        bid_depth_notional: Some(1_000.0),
        ask_depth_notional: Some(1_000.0),
        depth_imbalance: Some(depth),
        depth_samples: Some(2),
        coverage: MicrostructureSourceCoverage {
            cvd: true,
            open_interest: true,
            liquidation: false,
            orderbook_depth: true,
        },
    }
}

fn candle(open_time: i64, close: f64, high: f64, low: f64) -> Candle {
    Candle {
        open_time,
        close_time: open_time + 59_999,
        open: close,
        high,
        low,
        close,
        volume: 1.0,
        is_closed: true,
    }
}

fn input(
    ts: i64,
    phase: StaircasePhase,
    phase_started: bool,
    close: f64,
) -> StaircaseTransitionInput {
    StaircaseTransitionInput {
        ts,
        phase,
        phase_started,
        push_count: 3,
        close,
        impulse_bps: 80.0,
        base_low: Some(100.0),
        base_high: Some(102.0),
    }
}

#[test]
fn lifecycle_maps_formation_acceleration_and_exhaustion() {
    let mut detector = StaircaseTransitionDetector::default();

    let formation = detector.update(input(1, StaircasePhase::Building, true, 103.0));
    let acceleration = detector.update(input(2, StaircasePhase::Continuation, true, 105.0));
    let exhaustion = detector.update(input(3, StaircasePhase::Exhaustion, true, 104.0));

    assert_eq!(formation.state, StaircaseLifecycleState::Formation);
    assert!(formation.entered);
    assert_eq!(acceleration.state, StaircaseLifecycleState::Acceleration);
    assert!(acceleration.entered);
    assert_eq!(exhaustion.state, StaircaseLifecycleState::Exhaustion);
    assert!(exhaustion.entered);
}

#[test]
fn lifecycle_emits_first_break_retest_and_second_confirmation() {
    let mut detector = StaircaseTransitionDetector::default();
    detector.update(input(1, StaircasePhase::Exhaustion, true, 103.0));

    let first_break = detector.update(input(2, StaircasePhase::Breakdown, true, 99.0));
    let retest = detector.update(input(3, StaircasePhase::None, false, 101.0));
    let second = detector.update(input(4, StaircasePhase::None, false, 98.5));

    assert_eq!(first_break.state, StaircaseLifecycleState::FirstBreak);
    assert!(first_break.entered);
    assert_eq!(retest.state, StaircaseLifecycleState::Retest);
    assert!(retest.entered);
    assert_eq!(second.state, StaircaseLifecycleState::SecondConfirmation);
    assert!(second.entered);
}

#[test]
fn remaining_in_same_state_does_not_emit_duplicate_event() {
    let mut detector = StaircaseTransitionDetector::default();
    let first = detector.update(input(1, StaircasePhase::Building, true, 103.0));
    let repeated = detector.update(input(2, StaircasePhase::Building, false, 103.5));

    assert!(first.entered);
    assert!(!repeated.entered);
    assert_eq!(repeated.state, StaircaseLifecycleState::Formation);
}

#[test]
fn new_building_structure_resets_completed_break_cycle() {
    let mut detector = StaircaseTransitionDetector::default();
    detector.update(input(1, StaircasePhase::Breakdown, true, 99.0));
    detector.update(input(2, StaircasePhase::None, false, 101.0));
    detector.update(input(3, StaircasePhase::None, false, 98.0));
    let mut new_cycle = input(4, StaircasePhase::Building, true, 93.0);
    new_cycle.base_low = Some(90.0);
    new_cycle.base_high = Some(92.0);

    let transition = detector.update(new_cycle);

    assert_eq!(transition.state, StaircaseLifecycleState::Formation);
    assert!(transition.entered);
}

#[test]
fn new_building_structure_resets_unretested_first_break() {
    let mut detector = StaircaseTransitionDetector::default();
    detector.update(input(1, StaircasePhase::Breakdown, true, 99.0));
    let mut new_cycle = input(2, StaircasePhase::Building, true, 93.0);
    new_cycle.base_low = Some(90.0);
    new_cycle.base_high = Some(92.0);

    let transition = detector.update(new_cycle);

    assert_eq!(transition.state, StaircaseLifecycleState::Formation);
    assert!(transition.entered);
}

#[test]
fn insufficient_pushes_do_not_start_formation() {
    let mut detector = StaircaseTransitionDetector::default();
    let mut sample = input(1, StaircasePhase::Building, true, 103.0);
    sample.push_count = 1;

    let transition = detector.update(sample);

    assert_eq!(transition.state, StaircaseLifecycleState::None);
    assert!(!transition.entered);
}

#[test]
fn microstructure_window_features_never_read_future_records() {
    let cache = HistoricalMicrostructureCache::from_records(vec![
        micro(0, 1.0, 100.0, -0.2),
        micro(60_000, 2.0, 101.0, -0.1),
        micro(120_000, 5.0, 103.0, 0.2),
        micro(180_000, 100.0, 200.0, -0.9),
    ]);

    let features = cache.window_features(120_000);

    assert_eq!(features.last_observation_ts, Some(120_000));
    assert_eq!(features.cvd_delta_3m, Some(8.0));
    assert_eq!(features.cvd_delta_5m, Some(8.0));
    assert_eq!(features.cvd_acceleration, Some(6.0));
    assert_eq!(features.oi_change_bps_5m, Some(300.0));
    assert_eq!(features.depth_imbalance, Some(0.2));
    assert_eq!(features.depth_change_3m, Some(0.4));
    assert_eq!(features.depth_flipped, Some(true));
}

#[test]
fn transition_labels_fixed_ten_minute_long_and_short_direction() {
    let mut rising = vec![candle(60_000, 100.02, 100.04, 99.99); 10];
    rising[9] = candle(600_000, 101.0, 101.1, 100.9);
    let mut falling = vec![candle(60_000, 99.98, 100.01, 99.96); 10];
    falling[9] = candle(600_000, 99.0, 99.1, 98.9);

    let long = label_transition_event(&rising, 100.0, MarketDirection::Long).unwrap();
    let short = label_transition_event(&falling, 100.0, MarketDirection::Short).unwrap();

    assert!(long.fixed_10m_win);
    assert!(short.fixed_10m_win);
}

#[test]
fn same_candle_target_and_stop_touch_is_counted_as_loss() {
    let mut future = vec![candle(60_000, 100.0, 100.01, 99.99); 10];
    future[0] = candle(60_000, 100.0, 100.10, 99.80);

    let label = label_transition_event(&future, 100.0, MarketDirection::Long).unwrap();

    assert_eq!(label.touch, TransitionTouchOutcome::Loss);
}

#[test]
fn chronological_range_is_left_closed_and_right_open() {
    let range = ChronologicalRange::new(100, 200).unwrap();

    assert!(!range.contains(99));
    assert!(range.contains(100));
    assert!(range.contains(199));
    assert!(!range.contains(200));
}

#[test]
fn training_quartiles_are_deterministic_and_require_enough_values() {
    let values = (0..100).map(|value| value as f64).collect::<Vec<_>>();

    assert_eq!(training_quartiles(&values), Some((25.0, 75.0)));
    assert_eq!(training_quartiles(&values[..19]), None);
}

#[test]
fn factor_slope_requires_two_finite_values_and_positive_elapsed_minutes() {
    assert_eq!(
        factor_slope_per_minute(Some(10.0), Some(16.0), 3),
        Some(2.0)
    );
    assert_eq!(factor_slope_per_minute(None, Some(16.0), 3), None);
    assert_eq!(factor_slope_per_minute(Some(10.0), Some(f64::NAN), 3), None);
    assert_eq!(factor_slope_per_minute(Some(10.0), Some(16.0), 0), None);
}
