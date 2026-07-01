use std::collections::BTreeMap;

use serde::Serialize;
use trading_system::{
    backtest::{BacktestCacheKey, BacktestSeriesCache},
    features::engine::{build_staircase_snapshot, build_supertrend_snapshot},
    research::{
        microstructure::{HistoricalMicrostructureCache, MicrostructureWindowFeatures},
        staircase_transition::{
            ChronologicalRange, StaircaseLifecycleState, StaircaseTransitionDetector,
            StaircaseTransitionInput, TransitionEventLabel, TransitionTouchOutcome,
            factor_slope_per_minute, label_transition_event, training_quartiles,
        },
    },
    types::{Candle, MarketDirection},
};

#[derive(Debug, Clone)]
struct Event {
    ts: i64,
    state: StaircaseLifecycleState,
    direction: MarketDirection,
    label: TransitionEventLabel,
    path: PathExcursion,
    factors: FactorValues,
    slopes_5m: FactorSlopes,
}

#[derive(Debug, Clone, Copy, Default)]
struct PathExcursion {
    max_favorable_bps: f64,
    max_adverse_bps: f64,
    close_10m_bps: f64,
}

#[derive(Debug, Clone, Copy)]
struct FactorValues {
    cvd_3m_support: Option<f64>,
    cvd_acceleration_support: Option<f64>,
    oi_change_bps: Option<f64>,
    depth_support: Option<f64>,
    depth_change_support: Option<f64>,
    price_cvd_divergence: Option<f64>,
}

#[derive(Debug, Clone, Copy, Default)]
struct FactorSlopes {
    cvd_3m_support_per_min: Option<f64>,
    oi_change_bps_per_min: Option<f64>,
    depth_support_per_min: Option<f64>,
}

#[test]
fn first_break_walk_forward_marks_missing_training_depth_unavailable() {
    let training = ChronologicalRange::new(0, 60_000).unwrap();
    let validation = ChronologicalRange::new(60_000, 120_000).unwrap();

    let result = first_break_walk_forward(&[], "missing-depth", training, validation);

    assert_eq!(result["available"].as_bool(), Some(false));
    assert_eq!(result["validation_passed"].as_bool(), Some(false));
}

#[test]
fn numeric_bucket_labels_boundaries_are_stable() {
    let buckets = [
        ("neg", f64::NEG_INFINITY, 0.0),
        ("low", 0.0, 0.5),
        ("high", 0.5, f64::INFINITY),
    ];

    assert_eq!(numeric_bucket_label(-0.1, &buckets), "neg");
    assert_eq!(numeric_bucket_label(0.0, &buckets), "low");
    assert_eq!(numeric_bucket_label(0.5, &buckets), "high");
}

#[test]
fn path_excursion_reports_short_favorable_and_adverse_bps() {
    let future = vec![
        Candle {
            open_time: 0,
            close_time: 59_999,
            open: 100.0,
            high: 100.8,
            low: 99.4,
            close: 99.8,
            volume: 1.0,
            is_closed: true,
        },
        Candle {
            open_time: 60_000,
            close_time: 119_999,
            open: 99.8,
            high: 100.3,
            low: 98.7,
            close: 99.0,
            volume: 1.0,
            is_closed: true,
        },
    ];

    let path = path_excursion(&future, 100.0, MarketDirection::Short).unwrap();

    assert!((path.max_favorable_bps - 130.0).abs() < 1e-9);
    assert!((path.max_adverse_bps - 80.0).abs() < 1e-9);
    assert!((path.close_10m_bps - 100.0).abs() < 1e-9);
}

#[test]
fn distribution_reports_upper_quantiles_for_risk_tolerance() {
    let stats = distribution([1.0, 2.0, 3.0, 4.0].into_iter());

    assert_eq!(stats["median"].as_f64(), Some(3.0));
    assert_eq!(stats["p75"].as_f64(), Some(4.0));
    assert_eq!(stats["p90"].as_f64(), Some(4.0));
}

#[test]
fn stop_tolerance_grid_marks_adverse_excursions_as_stopped() {
    let mut first = sample_short_event(1, true, 10.0);
    first.path.max_adverse_bps = 8.0;
    let mut second = sample_short_event(2, true, 10.0);
    second.path.max_adverse_bps = 18.0;
    let mut third = sample_short_event(3, false, -10.0);
    third.path.max_adverse_bps = 30.0;
    let events = [&first, &second, &third];

    let grid = stop_tolerance_grid(&events, &[12.0, 20.0]);

    assert_eq!(grid[0]["stop_bps"].as_f64(), Some(12.0));
    assert_eq!(grid[0]["retained_samples"].as_u64(), Some(1));
    assert_eq!(grid[0]["stopped_samples"].as_u64(), Some(2));
    assert_eq!(grid[1]["retained_samples"].as_u64(), Some(2));
    assert_eq!(grid[1]["fixed_10m_wins"].as_u64(), Some(2));
}

#[test]
fn adverse_risk_filter_grid_reports_safety_and_expectancy() {
    let mut safe_win = sample_short_event(1, true, 12.0);
    safe_win.path.max_adverse_bps = 8.0;
    safe_win.slopes_5m.cvd_3m_support_per_min = Some(-2.0);
    safe_win.factors.price_cvd_divergence = Some(1.0);
    let mut unsafe_win = sample_short_event(2, true, 12.0);
    unsafe_win.path.max_adverse_bps = 22.0;
    unsafe_win.slopes_5m.cvd_3m_support_per_min = Some(-2.0);
    unsafe_win.factors.price_cvd_divergence = Some(0.0);
    let mut unsafe_loss = sample_short_event(3, false, -12.0);
    unsafe_loss.path.max_adverse_bps = 28.0;
    unsafe_loss.slopes_5m.cvd_3m_support_per_min = Some(1.0);
    unsafe_loss.factors.price_cvd_divergence = Some(0.0);
    let events = [&safe_win, &unsafe_win, &unsafe_loss];

    let grid = adverse_risk_filter_grid(&events, 20.0);

    let divergence = grid
        .iter()
        .find(|row| row["filter"].as_str() == Some("price_cvd_divergence"))
        .unwrap();
    assert_eq!(divergence["samples"].as_u64(), Some(1));
    assert_eq!(divergence["safe_under_stop_rate"].as_f64(), Some(1.0));
    assert_eq!(divergence["fixed_10m_win_rate"].as_f64(), Some(1.0));
}

#[test]
fn formal_candidate_builder_splits_price_cvd_divergence_variant() {
    let mut divergent = sample_short_event(200_000, true, 12.0);
    divergent.factors.price_cvd_divergence = Some(1.0);
    let mut no_divergence = sample_short_event(210_000, false, -12.0);
    no_divergence.factors.price_cvd_divergence = Some(0.0);
    let events = vec![divergent, no_divergence];

    let candidates = build_formal_research_candidates(&events, 0, 300_000);

    assert_eq!(candidates.len(), 2);
    assert_eq!(
        candidates[1]["candidate"].as_str(),
        Some("SecondConfirmation-Short-OiPositive-DepthWorsening-PriceCvdDivergence")
    );
    assert_eq!(candidates[1]["all"]["samples"].as_u64(), Some(1));
    assert!(
        candidates[1]["filters"]
            .as_array()
            .unwrap()
            .iter()
            .any(|filter| filter.as_str() == Some("price_cvd_divergence>=0.5"))
    );
}

fn sample_short_event(ts: i64, fixed_10m_win: bool, close_10m_bps: f64) -> Event {
    Event {
        ts,
        state: StaircaseLifecycleState::SecondConfirmation,
        direction: MarketDirection::Short,
        label: TransitionEventLabel {
            fixed_10m_win,
            touch: TransitionTouchOutcome::Timeout,
        },
        path: PathExcursion {
            max_favorable_bps: 20.0,
            max_adverse_bps: 0.0,
            close_10m_bps,
        },
        factors: FactorValues {
            cvd_3m_support: None,
            cvd_acceleration_support: None,
            oi_change_bps: None,
            depth_support: None,
            depth_change_support: None,
            price_cvd_divergence: Some(1.0),
        },
        slopes_5m: FactorSlopes {
            cvd_3m_support_per_min: Some(-2.0),
            oi_change_bps_per_min: Some(0.1),
            depth_support_per_min: Some(-0.1),
        },
    }
}

#[test]
fn formal_research_candidate_report_includes_fixed_touch_and_recent_splits() {
    let event = Event {
        ts: 200_000,
        state: StaircaseLifecycleState::SecondConfirmation,
        direction: MarketDirection::Short,
        label: TransitionEventLabel {
            fixed_10m_win: true,
            touch: TransitionTouchOutcome::Win,
        },
        path: PathExcursion {
            max_favorable_bps: 12.0,
            max_adverse_bps: 4.0,
            close_10m_bps: 8.0,
        },
        factors: FactorValues {
            cvd_3m_support: None,
            cvd_acceleration_support: None,
            oi_change_bps: None,
            depth_support: None,
            depth_change_support: None,
            price_cvd_divergence: Some(1.0),
        },
        slopes_5m: FactorSlopes {
            cvd_3m_support_per_min: Some(-2.0),
            oi_change_bps_per_min: Some(0.1),
            depth_support_per_min: Some(-0.1),
        },
    };
    let report = formal_research_candidate_report(
        "SecondConfirmation-Short-OiPositive-DepthWorsening",
        &[&event],
        100_000,
    );

    assert_eq!(
        report["candidate"].as_str(),
        Some("SecondConfirmation-Short-OiPositive-DepthWorsening")
    );
    assert_eq!(report["status"].as_str(), Some("research_only"));
    assert_eq!(
        report["settlement_models"]["fixed_10m"]["hold_minutes"].as_u64(),
        Some(10)
    );
    assert_eq!(
        report["settlement_models"]["fixed_10m"]["payout_r"].as_f64(),
        Some(0.8)
    );
    assert_eq!(report["all"]["samples"].as_u64(), Some(1));
    assert_eq!(report["recent_120d"]["samples"].as_u64(), Some(1));
    assert_eq!(
        report["path_10m"]["all"]["max_adverse_bps"]["median"].as_f64(),
        Some(4.0)
    );
    assert_eq!(
        report["promotion"]["eligible_for_paper"].as_bool(),
        Some(false)
    );
}

#[derive(Debug, Clone, Default, Serialize)]
struct Stats {
    samples: usize,
    fixed_wins: usize,
    touch_wins: usize,
    touch_losses: usize,
    touch_timeouts: usize,
}

impl Stats {
    fn record(&mut self, label: TransitionEventLabel) {
        self.samples += 1;
        self.fixed_wins += label.fixed_10m_win as usize;
        match label.touch {
            TransitionTouchOutcome::Win => self.touch_wins += 1,
            TransitionTouchOutcome::Loss => self.touch_losses += 1,
            TransitionTouchOutcome::Timeout => self.touch_timeouts += 1,
        }
    }

    fn fixed_win_rate(&self) -> Option<f64> {
        (self.samples > 0).then(|| self.fixed_wins as f64 / self.samples as f64)
    }

    fn fixed_expectancy(&self) -> Option<f64> {
        self.fixed_win_rate().map(binary_expectancy)
    }

    fn touch_expectancy(&self) -> Option<f64> {
        let resolved = self.touch_wins + self.touch_losses;
        (resolved > 0).then(|| binary_expectancy(self.touch_wins as f64 / resolved as f64))
    }
}

#[derive(Debug, Serialize)]
struct SplitResult {
    state: StaircaseLifecycleState,
    direction: MarketDirection,
    variant: String,
    discovery: Stats,
    validation: Stats,
    discovery_fixed_expectancy: Option<f64>,
    validation_fixed_expectancy: Option<f64>,
    discovery_touch_expectancy: Option<f64>,
    validation_touch_expectancy: Option<f64>,
    stable_fixed_candidate: bool,
    stable_touch_candidate: bool,
    stable_candidate: bool,
}

#[test]
#[ignore = "historical staircase lifecycle state-transition research"]
fn staircase_state_transition_90d_research() {
    let candles = BacktestSeriesCache::new(".cache/backtest")
        .load_recent_candles(
            &BacktestCacheKey::new("futures", "BTCUSDT", Some("PERPETUAL"), "1m"),
            500_000,
        )
        .expect("load candle cache")
        .expect("500k candle cache must exist");
    let cache_path = std::env::var("STAIRCASE_MICROSTRUCTURE_CACHE")
        .unwrap_or_else(|_| ".cache/research/microstructure_BTCUSDT_1m_90d.jsonl".to_string());
    let microstructure =
        HistoricalMicrostructureCache::load_jsonl(&cache_path).expect("load microstructure cache");
    let first_ts = microstructure
        .records()
        .first()
        .expect("microstructure data")
        .ts;
    let last_ts = microstructure
        .records()
        .last()
        .expect("microstructure data")
        .ts;
    let split_ts = first_ts + 60 * 24 * 60 * 60 * 1_000;
    let events = collect_events(&candles, &microstructure, first_ts, last_ts);
    let states = [
        StaircaseLifecycleState::Formation,
        StaircaseLifecycleState::Acceleration,
        StaircaseLifecycleState::Exhaustion,
        StaircaseLifecycleState::FirstBreak,
        StaircaseLifecycleState::Retest,
        StaircaseLifecycleState::SecondConfirmation,
    ];
    let directions = [MarketDirection::Long, MarketDirection::Short];
    let mut results = Vec::new();

    for state in states {
        for direction in directions {
            let group = events
                .iter()
                .filter(|event| event.state == state && event.direction == direction)
                .collect::<Vec<_>>();
            results.push(split_result(
                state,
                direction,
                "baseline",
                &group,
                split_ts,
                |_| true,
            ));
            for factor in Factor::ALL {
                let discovery_values = group
                    .iter()
                    .filter(|event| event.ts < split_ts)
                    .filter_map(|event| factor.value(event.factors))
                    .collect::<Vec<_>>();
                let Some((q25, q75)) = quartiles(discovery_values) else {
                    continue;
                };
                results.push(split_result(
                    state,
                    direction,
                    &format!("{}<=q25({q25:.4})", factor.label()),
                    &group,
                    split_ts,
                    |event| {
                        factor
                            .value(event.factors)
                            .is_some_and(|value| value <= q25)
                    },
                ));
                results.push(split_result(
                    state,
                    direction,
                    &format!("{}>=q75({q75:.4})", factor.label()),
                    &group,
                    split_ts,
                    |event| {
                        factor
                            .value(event.factors)
                            .is_some_and(|value| value >= q75)
                    },
                ));
            }
        }
    }

    print_results(&results);
    let stable_fixed = results
        .iter()
        .filter(|result| result.stable_fixed_candidate)
        .count();
    let stable_touch = results
        .iter()
        .filter(|result| result.stable_touch_candidate)
        .count();
    let period_days = ((last_ts + 60_000 - first_ts) / (24 * 60 * 60 * 1_000)).max(1);
    let artifact = serde_json::json!({
        "microstructure_cache": cache_path,
        "period_days": period_days,
        "period_start_ms": first_ts,
        "discovery_end_ms": split_ts,
        "period_end_ms": last_ts,
        "event_count": events.len(),
        "stable_fixed_candidate_count": stable_fixed,
        "stable_touch_candidate_count": stable_touch,
        "criteria": {
            "total_samples": 100,
            "validation_samples": 30,
            "payout_r": 0.8,
            "hold_minutes": 10,
            "risk_bps": 10
        },
        "results": results,
        "factor_trajectories_5m": build_factor_trajectory_report(&events),
        "notes": [
            "research only; live and paper registries unchanged",
            "factor quantiles are fitted on the first 60 days only",
            "missing factor values are excluded rather than filled with zero"
        ]
    });
    std::fs::create_dir_all("artifacts/research_runs").expect("create artifact dir");
    std::fs::write(
        format!(
            "artifacts/research_runs/2026-06-30-staircase-state-transition-{period_days}d.json"
        ),
        serde_json::to_vec_pretty(&artifact).unwrap(),
    )
    .expect("write state-transition artifact");

    let walk_forward = build_walk_forward_artifact(&events, first_ts, last_ts + 60_000);
    std::fs::write(
        format!(
            "artifacts/research_runs/2026-06-30-staircase-short-walk-forward-{period_days}d.json"
        ),
        serde_json::to_vec_pretty(&walk_forward).unwrap(),
    )
    .expect("write walk-forward artifact");
}

fn build_walk_forward_artifact(events: &[Event], start_ts: i64, end_ts: i64) -> serde_json::Value {
    let day = 24 * 60 * 60 * 1_000;
    let period_days = (end_ts - start_ts) / day;
    assert!(period_days >= 60, "walk-forward requires at least 60 days");
    let first_60 = ChronologicalRange::new(start_ts, start_ts + 60 * day).unwrap();
    let mut walk_forward = Vec::new();
    let mut training_days = 60;
    while training_days < period_days {
        let validation_days = (period_days - training_days).min(30);
        let training = ChronologicalRange::new(start_ts, start_ts + training_days * day).unwrap();
        let validation =
            ChronologicalRange::new(training.end_ms, training.end_ms + validation_days * day)
                .unwrap();
        let label = format!("train_days_01_{training_days:03}_validate_next_{validation_days:02}");
        walk_forward.push(first_break_walk_forward(
            events, &label, training, validation,
        ));
        walk_forward.push(second_confirmation_walk_forward(
            events, &label, training, validation,
        ));
        walk_forward.push(acceleration_short_walk_forward(
            events, &label, training, validation,
        ));
        walk_forward.push(second_confirmation_oi_walk_forward(
            events, &label, training, validation, false,
        ));
        walk_forward.push(second_confirmation_oi_walk_forward(
            events, &label, training, validation, true,
        ));
        walk_forward.push(second_confirmation_sign_walk_forward(
            events, &label, training, validation, false,
        ));
        walk_forward.push(second_confirmation_sign_walk_forward(
            events, &label, training, validation, true,
        ));
        training_days += validation_days;
    }
    let frozen_threshold = first_break_walk_forward(
        events,
        "first60_threshold_only",
        first_60,
        ChronologicalRange::new(first_60.end_ms, (first_60.end_ms + day).min(end_ts)).unwrap(),
    )["depth_change_support_q25"]
        .as_f64();
    let frozen_acceleration_threshold = acceleration_short_walk_forward(
        events,
        "first60_threshold_only",
        first_60,
        ChronologicalRange::new(first_60.end_ms, (first_60.end_ms + day).min(end_ts)).unwrap(),
    )["cvd_3m_support_q25"]
        .as_f64()
        .expect("60-day acceleration CVD threshold");
    let frozen_second_oi = second_confirmation_oi_walk_forward(
        events,
        "first60_threshold_only",
        first_60,
        ChronologicalRange::new(first_60.end_ms, (first_60.end_ms + day).min(end_ts)).unwrap(),
        true,
    );
    let frozen_second_oi_threshold = frozen_second_oi["oi_slope_q75"]
        .as_f64()
        .expect("60-day second-confirmation OI threshold");
    let frozen_second_cvd_threshold = frozen_second_oi["cvd_slope_q25"]
        .as_f64()
        .expect("60-day second-confirmation CVD threshold");
    let segments = (0..(period_days + 29) / 30)
    .map(|segment_index| {
        let segment_start_day = segment_index * 30;
        let segment_end_day = (segment_start_day + 30).min(period_days);
        let label = format!("days_{:03}_{:03}", segment_start_day + 1, segment_end_day);
        let range = ChronologicalRange::new(
            start_ts + segment_start_day * day,
            start_ts + segment_end_day * day,
        ).unwrap();
        serde_json::json!({
            "segment": label,
            "start_ms": range.start_ms,
            "end_ms": range.end_ms,
            "first_break_short": stats_with_metrics(candidate_stats(
                events,
                range,
                StaircaseLifecycleState::FirstBreak,
                |event| frozen_threshold.is_some_and(|threshold| {
                    event.factors.depth_change_support.is_some_and(|value| value <= threshold)
                }),
            )),
            "second_confirmation_short": stats_with_metrics(candidate_stats(
                events,
                range,
                StaircaseLifecycleState::SecondConfirmation,
                |_| true,
            )),
            "acceleration_short_buy_absorption": stats_with_metrics(candidate_stats(
                events,
                range,
                StaircaseLifecycleState::Acceleration,
                |event| event.factors.cvd_3m_support.is_some_and(|value| value <= frozen_acceleration_threshold),
            )),
            "second_confirmation_oi_expansion": stats_with_metrics(candidate_stats(
                events,
                range,
                StaircaseLifecycleState::SecondConfirmation,
                |event| event.slopes_5m.oi_change_bps_per_min.is_some_and(|value| value >= frozen_second_oi_threshold),
            )),
            "second_confirmation_oi_expansion_buy_absorption": stats_with_metrics(candidate_stats(
                events,
                range,
                StaircaseLifecycleState::SecondConfirmation,
                |event| event.slopes_5m.oi_change_bps_per_min.is_some_and(|value| value >= frozen_second_oi_threshold)
                    && event.slopes_5m.cvd_3m_support_per_min.is_some_and(|value| value <= frozen_second_cvd_threshold),
            )),
            "second_confirmation_oi_positive": stats_with_metrics(candidate_stats(
                events,
                range,
                StaircaseLifecycleState::SecondConfirmation,
                |event| event.slopes_5m.oi_change_bps_per_min.is_some_and(|value| value > 0.0),
            )),
            "second_confirmation_oi_positive_buy_absorption": stats_with_metrics(candidate_stats(
                events,
                range,
                StaircaseLifecycleState::SecondConfirmation,
                |event| event.slopes_5m.oi_change_bps_per_min.is_some_and(|value| value > 0.0)
                    && event.slopes_5m.cvd_3m_support_per_min.is_some_and(|value| value < 0.0),
            )),
            "second_confirmation_oi_positive_depth_worsening": stats_with_metrics(candidate_stats(
                events,
                range,
                StaircaseLifecycleState::SecondConfirmation,
                |event| event.slopes_5m.oi_change_bps_per_min.is_some_and(|value| value > 0.0)
                    && event.slopes_5m.depth_support_per_min.is_some_and(|value| value < 0.0),
            )),
        })
    })
    .collect::<Vec<_>>();
    let first_break_segments_pass = segments
        .iter()
        .all(|segment| segment_stats_pass(&segment["first_break_short"]));
    let second_confirmation_segments_pass = segments
        .iter()
        .all(|segment| segment_stats_pass(&segment["second_confirmation_short"]));
    let acceleration_segments_pass = segments
        .iter()
        .all(|segment| segment_stats_pass(&segment["acceleration_short_buy_absorption"]));
    let second_oi_segments_pass = segments
        .iter()
        .all(|segment| segment_stats_pass(&segment["second_confirmation_oi_expansion"]));
    let second_oi_cvd_segments_pass = segments.iter().all(|segment| {
        segment_stats_pass(&segment["second_confirmation_oi_expansion_buy_absorption"])
    });
    let second_oi_positive_segments_pass = segments
        .iter()
        .all(|segment| segment_stats_pass(&segment["second_confirmation_oi_positive"]));
    let second_oi_positive_cvd_segments_pass = segments.iter().all(|segment| {
        segment_stats_pass(&segment["second_confirmation_oi_positive_buy_absorption"])
    });
    let first_break_forward_pass =
        candidate_windows_pass(&walk_forward, "FirstBreak-Short-DepthAbsorption");
    let second_confirmation_forward_pass =
        candidate_windows_pass(&walk_forward, "SecondConfirmation-Short");
    let acceleration_forward_pass =
        candidate_windows_pass(&walk_forward, "Acceleration-Short-BuyAbsorption");
    let second_oi_forward_pass =
        candidate_windows_pass(&walk_forward, "SecondConfirmation-Short-OiExpansion");
    let second_oi_cvd_forward_pass = candidate_windows_pass(
        &walk_forward,
        "SecondConfirmation-Short-OiExpansion-BuyAbsorption",
    );
    let second_oi_positive_forward_pass =
        candidate_windows_pass(&walk_forward, "SecondConfirmation-Short-OiPositive");
    let second_oi_positive_cvd_forward_pass = candidate_windows_pass(
        &walk_forward,
        "SecondConfirmation-Short-OiPositive-BuyAbsorption",
    );

    println!("walk-forward short candidates:");
    for result in &walk_forward {
        print_walk_forward(result);
    }
    serde_json::json!({
        "period_start_ms": start_ts,
        "period_end_ms": end_ts,
        "period_days": period_days,
        "frozen_monthly_depth_threshold": frozen_threshold,
        "frozen_acceleration_cvd_threshold": frozen_acceleration_threshold,
        "frozen_second_confirmation_oi_slope_threshold": frozen_second_oi_threshold,
        "frozen_second_confirmation_cvd_slope_threshold": frozen_second_cvd_threshold,
        "walk_forward": walk_forward,
        "segments": segments,
        "regime_buckets": build_regime_bucket_report(events, start_ts, end_ts),
        "formal_research_candidates": build_formal_research_candidates(events, start_ts, end_ts),
        "paper_eligibility": {
            "FirstBreak-Short-DepthAbsorption": {
                "forward_windows_pass": first_break_forward_pass,
                "all_segments_pass": first_break_segments_pass,
                "eligible": first_break_forward_pass && first_break_segments_pass
            },
            "SecondConfirmation-Short": {
                "forward_windows_pass": second_confirmation_forward_pass,
                "all_segments_pass": second_confirmation_segments_pass,
                "eligible": second_confirmation_forward_pass && second_confirmation_segments_pass
            },
            "Acceleration-Short-BuyAbsorption": {
                "forward_windows_pass": acceleration_forward_pass,
                "all_segments_pass": acceleration_segments_pass,
                "eligible": acceleration_forward_pass && acceleration_segments_pass
            },
            "SecondConfirmation-Short-OiExpansion": {
                "forward_windows_pass": second_oi_forward_pass,
                "all_segments_pass": second_oi_segments_pass,
                "eligible": second_oi_forward_pass && second_oi_segments_pass
            },
            "SecondConfirmation-Short-OiExpansion-BuyAbsorption": {
                "forward_windows_pass": second_oi_cvd_forward_pass,
                "all_segments_pass": second_oi_cvd_segments_pass,
                "eligible": second_oi_cvd_forward_pass && second_oi_cvd_segments_pass
            },
            "SecondConfirmation-Short-OiPositive": {
                "forward_windows_pass": second_oi_positive_forward_pass,
                "all_segments_pass": second_oi_positive_segments_pass,
                "eligible": second_oi_positive_forward_pass && second_oi_positive_segments_pass
            },
            "SecondConfirmation-Short-OiPositive-BuyAbsorption": {
                "forward_windows_pass": second_oi_positive_cvd_forward_pass,
                "all_segments_pass": second_oi_positive_cvd_segments_pass,
                "eligible": second_oi_positive_cvd_forward_pass && second_oi_positive_cvd_segments_pass
            }
        },
        "acceptance": {
            "validation_min_samples": 30,
            "fixed_10m_break_even_win_rate": 5.0 / 9.0,
            "first_touch_min_expectancy_r": -0.02
        },
        "notes": [
            "research only; no live or paper promotion",
            "FirstBreak depth q25 is fitted from each training range only",
            "SecondConfirmation has no fitted microstructure threshold"
        ]
    })
}

fn build_formal_research_candidates(
    events: &[Event],
    _start_ts: i64,
    end_ts: i64,
) -> Vec<serde_json::Value> {
    let recent_start = end_ts - 120 * 24 * 60 * 60 * 1_000;
    let second_confirmation_oi_depth = events
        .iter()
        .filter(|event| {
            event.state == StaircaseLifecycleState::SecondConfirmation
                && event.direction == MarketDirection::Short
                && event
                    .slopes_5m
                    .oi_change_bps_per_min
                    .is_some_and(|value| value > 0.0)
                && event
                    .slopes_5m
                    .depth_support_per_min
                    .is_some_and(|value| value < 0.0)
        })
        .collect::<Vec<_>>();

    let second_confirmation_oi_depth_divergence = second_confirmation_oi_depth
        .iter()
        .copied()
        .filter(|event| {
            event
                .factors
                .price_cvd_divergence
                .is_some_and(|value| value >= 0.5)
        })
        .collect::<Vec<_>>();

    vec![
        formal_research_candidate_report(
            "SecondConfirmation-Short-OiPositive-DepthWorsening",
            &second_confirmation_oi_depth,
            recent_start,
        ),
        formal_research_candidate_report_with_extra_filters(
            "SecondConfirmation-Short-OiPositive-DepthWorsening-PriceCvdDivergence",
            &second_confirmation_oi_depth_divergence,
            recent_start,
            &["price_cvd_divergence>=0.5"],
        ),
    ]
}

fn formal_research_candidate_report(
    candidate: &str,
    events: &[&Event],
    recent_start: i64,
) -> serde_json::Value {
    formal_research_candidate_report_with_extra_filters(candidate, events, recent_start, &[])
}

fn formal_research_candidate_report_with_extra_filters(
    candidate: &str,
    events: &[&Event],
    recent_start: i64,
    extra_filters: &[&str],
) -> serde_json::Value {
    let all = stats_for_events(events.iter().copied());
    let recent = stats_for_events(
        events
            .iter()
            .copied()
            .filter(|event| event.ts >= recent_start),
    );
    let older = stats_for_events(
        events
            .iter()
            .copied()
            .filter(|event| event.ts < recent_start),
    );
    let all_metrics = stats_with_metrics(all);
    let recent_metrics = stats_with_metrics(recent);
    let older_metrics = stats_with_metrics(older);
    let eligible_for_paper = all_metrics["samples"].as_u64().unwrap_or(0) >= 100
        && recent_metrics["samples"].as_u64().unwrap_or(0) >= 30
        && all_metrics["fixed_win_rate"]
            .as_f64()
            .is_some_and(|rate| rate >= 0.65)
        && recent_metrics["fixed_win_rate"]
            .as_f64()
            .is_some_and(|rate| rate >= 0.65)
        && all_metrics["touch_expectancy_r"]
            .as_f64()
            .is_some_and(|expectancy| expectancy >= -0.02)
        && recent_metrics["touch_expectancy_r"]
            .as_f64()
            .is_some_and(|expectancy| expectancy >= -0.02);

    let mut filters = vec![
        "state=SecondConfirmation",
        "direction=Short",
        "oi_change_bps_per_min>0",
        "depth_support_per_min<0",
    ];
    filters.extend_from_slice(extra_filters);

    serde_json::json!({
        "candidate": candidate,
        "status": "research_only",
        "description": "short second-confirmation with positive OI slope and worsening directional depth support",
        "filters": filters,
        "settlement_models": {
            "fixed_10m": {
                "hold_minutes": 10,
                "payout_r": 0.8,
                "meaning": "event-contract style fixed 10 minute settlement"
            },
            "first_touch": {
                "target_r": 0.8,
                "stop_r": 1.0,
                "max_hold_minutes": 10,
                "meaning": "first +0.8R or -1R touch before timeout"
            }
        },
        "all": all_metrics,
        "older_than_recent_120d": older_metrics,
        "recent_120d": recent_metrics,
        "path_10m": {
            "all": path_distribution(events.iter().copied()),
            "fixed_10m_winners": path_distribution(events.iter().copied().filter(|event| event.label.fixed_10m_win)),
            "fixed_10m_losers": path_distribution(events.iter().copied().filter(|event| !event.label.fixed_10m_win)),
            "recent_120d": path_distribution(events.iter().copied().filter(|event| event.ts >= recent_start)),
        },
        "risk_tolerance_grid": stop_tolerance_grid(events, &[12.0, 16.0, 20.0, 25.0]),
        "adverse_risk_filter_grid": adverse_risk_filter_grid(events, 20.0),
        "promotion": {
            "eligible_for_paper": eligible_for_paper,
            "min_all_samples": 100,
            "min_recent_samples": 30,
            "min_fixed_win_rate": 0.65,
            "min_touch_expectancy_r": -0.02,
            "reason": if eligible_for_paper {
                "passes preliminary sample and expectancy gates"
            } else {
                "sample size or touch expectancy still insufficient for paper promotion"
            }
        }
    })
}

fn stop_tolerance_grid(events: &[&Event], stops_bps: &[f64]) -> Vec<serde_json::Value> {
    stops_bps
        .iter()
        .copied()
        .map(|stop_bps| {
            let retained = events
                .iter()
                .copied()
                .filter(|event| event.path.max_adverse_bps <= stop_bps)
                .collect::<Vec<_>>();
            let stopped_samples = events.len().saturating_sub(retained.len());
            let fixed_wins = retained
                .iter()
                .filter(|event| event.label.fixed_10m_win)
                .count();
            let fixed_win_rate =
                (!retained.is_empty()).then(|| fixed_wins as f64 / retained.len() as f64);
            let retained_expectancy_r = fixed_win_rate.map(binary_expectancy);
            let stopped_fixed_winners = events
                .iter()
                .filter(|event| event.path.max_adverse_bps > stop_bps && event.label.fixed_10m_win)
                .count();
            let stopped_fixed_losers = events
                .iter()
                .filter(|event| event.path.max_adverse_bps > stop_bps && !event.label.fixed_10m_win)
                .count();
            serde_json::json!({
                "stop_bps": stop_bps,
                "total_samples": events.len(),
                "retained_samples": retained.len(),
                "stopped_samples": stopped_samples,
                "fixed_10m_wins": fixed_wins,
                "fixed_10m_win_rate": fixed_win_rate,
                "retained_fixed_expectancy_r": retained_expectancy_r,
                "stopped_fixed_winners": stopped_fixed_winners,
                "stopped_fixed_losers": stopped_fixed_losers,
                "retained_path": path_distribution(retained.iter().copied()),
            })
        })
        .collect()
}

fn adverse_risk_filter_grid(events: &[&Event], stop_bps: f64) -> Vec<serde_json::Value> {
    let filters: [(&str, fn(&Event) -> bool); 8] = [
        ("all", |_| true),
        ("price_cvd_divergence", |event| {
            event
                .factors
                .price_cvd_divergence
                .is_some_and(|value| value >= 0.5)
        }),
        ("strong_buy_absorption", |event| {
            event
                .slopes_5m
                .cvd_3m_support_per_min
                .is_some_and(|value| value < -1.0)
        }),
        ("seller_followthrough", |event| {
            event
                .slopes_5m
                .cvd_3m_support_per_min
                .is_some_and(|value| value >= 0.0)
        }),
        ("oi_slope_0_to_0_20", |event| {
            event
                .slopes_5m
                .oi_change_bps_per_min
                .is_some_and(|value| (0.0..0.20).contains(&value))
        }),
        ("oi_slope_0_20_to_0_50", |event| {
            event
                .slopes_5m
                .oi_change_bps_per_min
                .is_some_and(|value| (0.20..0.50).contains(&value))
        }),
        ("oi_slope_0_50_plus", |event| {
            event
                .slopes_5m
                .oi_change_bps_per_min
                .is_some_and(|value| value >= 0.50)
        }),
        ("depth_worsening_strong", |event| {
            event
                .slopes_5m
                .depth_support_per_min
                .is_some_and(|value| value < -0.1)
        }),
    ];

    filters
        .iter()
        .map(|(name, predicate)| {
            let matched = events
                .iter()
                .copied()
                .filter(|event| predicate(event))
                .collect::<Vec<_>>();
            adverse_risk_filter_row(name, &matched, stop_bps)
        })
        .collect()
}

fn adverse_risk_filter_row(name: &str, events: &[&Event], stop_bps: f64) -> serde_json::Value {
    let samples = events.len();
    let safe_samples = events
        .iter()
        .filter(|event| event.path.max_adverse_bps <= stop_bps)
        .count();
    let fixed_wins = events
        .iter()
        .filter(|event| event.label.fixed_10m_win)
        .count();
    let unsafe_fixed_winners = events
        .iter()
        .filter(|event| event.path.max_adverse_bps > stop_bps && event.label.fixed_10m_win)
        .count();
    let unsafe_fixed_losers = events
        .iter()
        .filter(|event| event.path.max_adverse_bps > stop_bps && !event.label.fixed_10m_win)
        .count();
    let fixed_win_rate = (samples > 0).then(|| fixed_wins as f64 / samples as f64);

    serde_json::json!({
        "filter": name,
        "stop_bps": stop_bps,
        "samples": samples,
        "safe_under_stop_samples": safe_samples,
        "safe_under_stop_rate": (samples > 0).then(|| safe_samples as f64 / samples as f64),
        "fixed_10m_wins": fixed_wins,
        "fixed_10m_win_rate": fixed_win_rate,
        "fixed_expectancy_r": fixed_win_rate.map(binary_expectancy),
        "unsafe_fixed_winners": unsafe_fixed_winners,
        "unsafe_fixed_losers": unsafe_fixed_losers,
        "path_10m": path_distribution(events.iter().copied()),
    })
}

fn path_distribution<'a>(events: impl Iterator<Item = &'a Event>) -> serde_json::Value {
    let events = events.collect::<Vec<_>>();
    serde_json::json!({
        "samples": events.len(),
        "max_favorable_bps": distribution(events.iter().map(|event| event.path.max_favorable_bps)),
        "max_adverse_bps": distribution(events.iter().map(|event| event.path.max_adverse_bps)),
        "close_10m_bps": distribution(events.iter().map(|event| event.path.close_10m_bps)),
    })
}

fn build_regime_bucket_report(events: &[Event], start_ts: i64, end_ts: i64) -> serde_json::Value {
    let recent_start = end_ts - 120 * 24 * 60 * 60 * 1_000;
    let candidate = events
        .iter()
        .filter(|event| {
            event.state == StaircaseLifecycleState::SecondConfirmation
                && event.direction == MarketDirection::Short
                && event
                    .slopes_5m
                    .oi_change_bps_per_min
                    .is_some_and(|value| value > 0.0)
        })
        .collect::<Vec<_>>();

    serde_json::json!({
        "candidate": "SecondConfirmation-Short-OiPositive",
        "period_start_ms": start_ts,
        "period_end_ms": end_ts,
        "recent_start_ms": recent_start,
        "all": stats_with_metrics(stats_for_events(candidate.iter().copied())),
        "older_than_recent_120d": stats_with_metrics(stats_for_events(
            candidate.iter().copied().filter(|event| event.ts < recent_start),
        )),
        "recent_120d": stats_with_metrics(stats_for_events(
            candidate.iter().copied().filter(|event| event.ts >= recent_start),
        )),
        "buckets": {
            "oi_slope_bps_per_min": bucketed_stats(
                candidate.iter().copied(),
                &[
                    ("0_to_0.20", 0.0, 0.20),
                    ("0.20_to_0.50", 0.20, 0.50),
                    ("0.50_plus", 0.50, f64::INFINITY),
                ],
                |event| event.slopes_5m.oi_change_bps_per_min,
            ),
            "cvd_support_slope_btc_per_min": bucketed_stats(
                candidate.iter().copied(),
                &[
                    ("strong_buy_absorption", f64::NEG_INFINITY, -1.0),
                    ("mild_buy_absorption", -1.0, 0.0),
                    ("seller_followthrough", 0.0, f64::INFINITY),
                ],
                |event| event.slopes_5m.cvd_3m_support_per_min,
            ),
            "depth_support_slope": bucketed_stats(
                candidate.iter().copied(),
                &[
                    ("depth_worsening", f64::NEG_INFINITY, 0.0),
                    ("depth_improving", 0.0, f64::INFINITY),
                ],
                |event| event.slopes_5m.depth_support_per_min,
            ),
            "price_cvd_divergence": bucketed_stats(
                candidate.iter().copied(),
                &[
                    ("no_divergence", f64::NEG_INFINITY, 0.5),
                    ("divergence", 0.5, f64::INFINITY),
                ],
                |event| event.factors.price_cvd_divergence,
            ),
        },
        "compound_gates": {
            "strong_buy_absorption": compound_gate_report(
                &candidate,
                recent_start,
                |event| event.slopes_5m.cvd_3m_support_per_min.is_some_and(|value| value < -1.0),
            ),
            "price_cvd_divergence": compound_gate_report(
                &candidate,
                recent_start,
                |event| event.factors.price_cvd_divergence.is_some_and(|value| value >= 0.5),
            ),
            "depth_worsening": compound_gate_report(
                &candidate,
                recent_start,
                |event| event.slopes_5m.depth_support_per_min.is_some_and(|value| value < 0.0),
            ),
            "buy_absorption_and_divergence": compound_gate_report(
                &candidate,
                recent_start,
                |event| event.slopes_5m.cvd_3m_support_per_min.is_some_and(|value| value < -1.0)
                    && event.factors.price_cvd_divergence.is_some_and(|value| value >= 0.5),
            ),
            "depth_worsening_and_divergence": compound_gate_report(
                &candidate,
                recent_start,
                |event| event.slopes_5m.depth_support_per_min.is_some_and(|value| value < 0.0)
                    && event.factors.price_cvd_divergence.is_some_and(|value| value >= 0.5),
            ),
            "buy_absorption_and_depth_worsening": compound_gate_report(
                &candidate,
                recent_start,
                |event| event.slopes_5m.cvd_3m_support_per_min.is_some_and(|value| value < -1.0)
                    && event.slopes_5m.depth_support_per_min.is_some_and(|value| value < 0.0),
            ),
            "buy_absorption_depth_worsening_and_divergence": compound_gate_report(
                &candidate,
                recent_start,
                |event| event.slopes_5m.cvd_3m_support_per_min.is_some_and(|value| value < -1.0)
                    && event.slopes_5m.depth_support_per_min.is_some_and(|value| value < 0.0)
                    && event.factors.price_cvd_divergence.is_some_and(|value| value >= 0.5),
            ),
        },
        "notes": [
            "research only; buckets are diagnostic and not live gates",
            "candidate means short SecondConfirmation with positive OI slope over the prior five minutes",
            "recent_120d is reported separately because the candidate is regime dependent"
        ]
    })
}

fn compound_gate_report(
    candidate: &[&Event],
    recent_start: i64,
    predicate: impl Fn(&Event) -> bool,
) -> serde_json::Value {
    let matched = candidate
        .iter()
        .copied()
        .filter(|event| predicate(event))
        .collect::<Vec<_>>();
    serde_json::json!({
        "all": stats_with_metrics(stats_for_events(matched.iter().copied())),
        "older_than_recent_120d": stats_with_metrics(stats_for_events(
            matched.iter().copied().filter(|event| event.ts < recent_start),
        )),
        "recent_120d": stats_with_metrics(stats_for_events(
            matched.iter().copied().filter(|event| event.ts >= recent_start),
        )),
    })
}

fn stats_for_events<'a>(events: impl Iterator<Item = &'a Event>) -> Stats {
    let mut stats = Stats::default();
    for event in events {
        stats.record(event.label);
    }
    stats
}

fn bucketed_stats<'a>(
    events: impl Iterator<Item = &'a Event>,
    buckets: &[(&str, f64, f64)],
    value: impl Fn(&Event) -> Option<f64>,
) -> Vec<serde_json::Value> {
    let mut grouped = buckets
        .iter()
        .map(|(label, _, _)| ((*label).to_string(), Stats::default()))
        .collect::<BTreeMap<_, _>>();
    let mut missing = Stats::default();

    for event in events {
        let Some(value) = value(event) else {
            missing.record(event.label);
            continue;
        };
        let label = numeric_bucket_label(value, buckets);
        grouped
            .entry(label)
            .or_insert_with(Stats::default)
            .record(event.label);
    }

    let mut report = grouped
        .into_iter()
        .map(|(bucket, stats)| {
            serde_json::json!({
                "bucket": bucket,
                "stats": stats_with_metrics(stats),
            })
        })
        .collect::<Vec<_>>();
    if missing.samples > 0 {
        report.push(serde_json::json!({
            "bucket": "missing",
            "stats": stats_with_metrics(missing),
        }));
    }
    report
}

fn numeric_bucket_label(value: f64, buckets: &[(&str, f64, f64)]) -> String {
    buckets
        .iter()
        .find(|(_, lower, upper)| value >= *lower && value < *upper)
        .map(|(label, _, _)| (*label).to_string())
        .unwrap_or_else(|| "out_of_range".to_string())
}

fn second_confirmation_sign_walk_forward(
    events: &[Event],
    label: &str,
    training: ChronologicalRange,
    validation: ChronologicalRange,
    require_buy_absorption: bool,
) -> serde_json::Value {
    let matches = |event: &Event| {
        event
            .slopes_5m
            .oi_change_bps_per_min
            .is_some_and(|value| value > 0.0)
            && (!require_buy_absorption
                || event
                    .slopes_5m
                    .cvd_3m_support_per_min
                    .is_some_and(|value| value < 0.0))
    };
    walk_forward_result(
        if require_buy_absorption {
            "SecondConfirmation-Short-OiPositive-BuyAbsorption"
        } else {
            "SecondConfirmation-Short-OiPositive"
        },
        label,
        training,
        validation,
        None,
        candidate_stats(
            events,
            training,
            StaircaseLifecycleState::SecondConfirmation,
            matches,
        ),
        candidate_stats(
            events,
            validation,
            StaircaseLifecycleState::SecondConfirmation,
            matches,
        ),
    )
}

fn second_confirmation_oi_walk_forward(
    events: &[Event],
    label: &str,
    training: ChronologicalRange,
    validation: ChronologicalRange,
    require_buy_absorption: bool,
) -> serde_json::Value {
    let training_events = events.iter().filter(|event| {
        training.contains(event.ts)
            && event.state == StaircaseLifecycleState::SecondConfirmation
            && event.direction == MarketDirection::Short
    });
    let oi_values = training_events
        .clone()
        .filter_map(|event| event.slopes_5m.oi_change_bps_per_min)
        .collect::<Vec<_>>();
    let cvd_values = training_events
        .filter_map(|event| event.slopes_5m.cvd_3m_support_per_min)
        .collect::<Vec<_>>();
    let (_, oi_q75) =
        training_quartiles(&oi_values).expect("SecondConfirmation training OI slopes");
    let (cvd_q25, _) =
        training_quartiles(&cvd_values).expect("SecondConfirmation training CVD slopes");
    let matches = |event: &Event| {
        event
            .slopes_5m
            .oi_change_bps_per_min
            .is_some_and(|value| value >= oi_q75)
            && (!require_buy_absorption
                || event
                    .slopes_5m
                    .cvd_3m_support_per_min
                    .is_some_and(|value| value <= cvd_q25))
    };
    let candidate = if require_buy_absorption {
        "SecondConfirmation-Short-OiExpansion-BuyAbsorption"
    } else {
        "SecondConfirmation-Short-OiExpansion"
    };
    let mut result = walk_forward_result(
        candidate,
        label,
        training,
        validation,
        None,
        candidate_stats(
            events,
            training,
            StaircaseLifecycleState::SecondConfirmation,
            matches,
        ),
        candidate_stats(
            events,
            validation,
            StaircaseLifecycleState::SecondConfirmation,
            matches,
        ),
    );
    result["oi_slope_q75"] = serde_json::json!(oi_q75);
    result["cvd_slope_q25"] = serde_json::json!(cvd_q25);
    result
}

fn acceleration_short_walk_forward(
    events: &[Event],
    label: &str,
    training: ChronologicalRange,
    validation: ChronologicalRange,
) -> serde_json::Value {
    let training_values = events
        .iter()
        .filter(|event| {
            training.contains(event.ts)
                && event.state == StaircaseLifecycleState::Acceleration
                && event.direction == MarketDirection::Short
        })
        .filter_map(|event| event.factors.cvd_3m_support)
        .collect::<Vec<_>>();
    let (q25, _) = training_quartiles(&training_values).expect("Acceleration training CVD values");
    let mut result = walk_forward_result(
        "Acceleration-Short-BuyAbsorption",
        label,
        training,
        validation,
        Some(q25),
        candidate_stats(
            events,
            training,
            StaircaseLifecycleState::Acceleration,
            |event| {
                event
                    .factors
                    .cvd_3m_support
                    .is_some_and(|value| value <= q25)
            },
        ),
        candidate_stats(
            events,
            validation,
            StaircaseLifecycleState::Acceleration,
            |event| {
                event
                    .factors
                    .cvd_3m_support
                    .is_some_and(|value| value <= q25)
            },
        ),
    );
    result["cvd_3m_support_q25"] = result["depth_change_support_q25"].take();
    result
}

fn candidate_windows_pass(results: &[serde_json::Value], candidate: &str) -> bool {
    let windows = results
        .iter()
        .filter(|result| result["candidate"].as_str() == Some(candidate))
        .collect::<Vec<_>>();
    !windows.is_empty()
        && windows
            .iter()
            .all(|result| result["validation_passed"].as_bool() == Some(true))
}

fn first_break_walk_forward(
    events: &[Event],
    label: &str,
    training: ChronologicalRange,
    validation: ChronologicalRange,
) -> serde_json::Value {
    let training_values = events
        .iter()
        .filter(|event| {
            training.contains(event.ts)
                && event.state == StaircaseLifecycleState::FirstBreak
                && event.direction == MarketDirection::Short
        })
        .filter_map(|event| event.factors.depth_change_support)
        .collect::<Vec<_>>();
    let Some((q25, _)) = training_quartiles(&training_values) else {
        let mut result = walk_forward_result(
            "FirstBreak-Short-DepthAbsorption",
            label,
            training,
            validation,
            None,
            Stats::default(),
            Stats::default(),
        );
        result["available"] = serde_json::json!(false);
        result["unavailable_reason"] = serde_json::json!("missing training depth coverage");
        return result;
    };
    let mut result = walk_forward_result(
        "FirstBreak-Short-DepthAbsorption",
        label,
        training,
        validation,
        Some(q25),
        candidate_stats(
            events,
            training,
            StaircaseLifecycleState::FirstBreak,
            |event| {
                event
                    .factors
                    .depth_change_support
                    .is_some_and(|value| value <= q25)
            },
        ),
        candidate_stats(
            events,
            validation,
            StaircaseLifecycleState::FirstBreak,
            |event| {
                event
                    .factors
                    .depth_change_support
                    .is_some_and(|value| value <= q25)
            },
        ),
    );
    result["available"] = serde_json::json!(true);
    result
}

fn second_confirmation_walk_forward(
    events: &[Event],
    label: &str,
    training: ChronologicalRange,
    validation: ChronologicalRange,
) -> serde_json::Value {
    walk_forward_result(
        "SecondConfirmation-Short",
        label,
        training,
        validation,
        None,
        candidate_stats(
            events,
            training,
            StaircaseLifecycleState::SecondConfirmation,
            |_| true,
        ),
        candidate_stats(
            events,
            validation,
            StaircaseLifecycleState::SecondConfirmation,
            |_| true,
        ),
    )
}

fn candidate_stats(
    events: &[Event],
    range: ChronologicalRange,
    state: StaircaseLifecycleState,
    predicate: impl Fn(&Event) -> bool,
) -> Stats {
    let mut stats = Stats::default();
    for event in events.iter().filter(|event| {
        range.contains(event.ts)
            && event.state == state
            && event.direction == MarketDirection::Short
            && predicate(event)
    }) {
        stats.record(event.label);
    }
    stats
}

fn walk_forward_result(
    candidate: &str,
    label: &str,
    training_range: ChronologicalRange,
    validation_range: ChronologicalRange,
    threshold: Option<f64>,
    training: Stats,
    validation: Stats,
) -> serde_json::Value {
    let validation_fixed_rate = validation.fixed_win_rate();
    let validation_touch = validation.touch_expectancy();
    let passed = validation.samples >= 30
        && validation_fixed_rate.is_some_and(|rate| rate > 5.0 / 9.0)
        && validation_touch.is_some_and(|expectancy| expectancy >= -0.02);
    serde_json::json!({
        "candidate": candidate,
        "window": label,
        "training_start_ms": training_range.start_ms,
        "training_end_ms": training_range.end_ms,
        "validation_start_ms": validation_range.start_ms,
        "validation_end_ms": validation_range.end_ms,
        "depth_change_support_q25": threshold,
        "training": stats_with_metrics(training),
        "validation": stats_with_metrics(validation),
        "validation_passed": passed
    })
}

fn stats_with_metrics(stats: Stats) -> serde_json::Value {
    serde_json::json!({
        "samples": stats.samples,
        "fixed_wins": stats.fixed_wins,
        "fixed_win_rate": stats.fixed_win_rate(),
        "fixed_expectancy_r": stats.fixed_expectancy(),
        "touch_wins": stats.touch_wins,
        "touch_losses": stats.touch_losses,
        "touch_timeouts": stats.touch_timeouts,
        "touch_expectancy_r": stats.touch_expectancy()
    })
}

fn print_walk_forward(result: &serde_json::Value) {
    println!(
        "  {} {} threshold={} | validation n={} fixed={:.2}% touchE={} pass={}",
        result["candidate"].as_str().unwrap_or("-"),
        result["window"].as_str().unwrap_or("-"),
        result["depth_change_support_q25"]
            .as_f64()
            .map_or_else(|| "none".to_string(), |value| format!("{value:.4}")),
        result["validation"]["samples"].as_u64().unwrap_or(0),
        result["validation"]["fixed_win_rate"]
            .as_f64()
            .unwrap_or(0.0)
            * 100.0,
        result["validation"]["touch_expectancy_r"]
            .as_f64()
            .map_or_else(|| "n/a".to_string(), |value| format!("{value:+.3}R")),
        result["validation_passed"].as_bool().unwrap_or(false),
    );
}

fn segment_stats_pass(stats: &serde_json::Value) -> bool {
    stats["samples"]
        .as_u64()
        .is_some_and(|samples| samples >= 30)
        && stats["fixed_win_rate"]
            .as_f64()
            .is_some_and(|rate| rate > 5.0 / 9.0)
        && stats["touch_expectancy_r"]
            .as_f64()
            .is_some_and(|expectancy| expectancy >= -0.02)
}

fn collect_events(
    candles: &[Candle],
    microstructure: &HistoricalMicrostructureCache,
    first_ts: i64,
    last_ts: i64,
) -> Vec<Event> {
    let start = candles
        .partition_point(|candle| candle.close_time < first_ts)
        .max(100);
    let end = candles.partition_point(|candle| candle.open_time <= last_ts);
    let mut detector = StaircaseTransitionDetector::default();
    let mut events = Vec::new();
    for index in start..end.min(candles.len().saturating_sub(10)) {
        let history = &candles[index - 99..=index];
        let supertrend = build_supertrend_snapshot(history, 10, 3.0);
        let staircase = build_staircase_snapshot(history, &supertrend);
        let transition = detector.update(StaircaseTransitionInput {
            ts: candles[index].close_time,
            phase: staircase.phase,
            phase_started: staircase.phase_started,
            push_count: staircase.push_count,
            close: candles[index].close,
            impulse_bps: staircase.impulse_bps,
            base_low: staircase.last_base_low,
            base_high: staircase.last_base_high,
        });
        if !transition.entered {
            continue;
        }
        let micro = microstructure.window_features(candles[index].close_time);
        let price_change_5m = price_change_bps(candles, index, 5);
        for direction in [MarketDirection::Long, MarketDirection::Short] {
            let Some(label) = label_transition_event(
                &candles[index + 1..=index + 10],
                candles[index].close,
                direction,
            ) else {
                continue;
            };
            events.push(Event {
                ts: transition.ts,
                state: transition.state,
                direction,
                label,
                path: path_excursion(
                    &candles[index + 1..=index + 10],
                    candles[index].close,
                    direction,
                )
                .unwrap_or_default(),
                factors: factor_values(&micro, price_change_5m, direction),
                slopes_5m: factor_slopes(
                    &microstructure.window_features(candles[index].close_time - 5 * 60_000),
                    &micro,
                    direction,
                ),
            });
        }
    }
    events
}

fn path_excursion(
    future: &[Candle],
    entry_price: f64,
    direction: MarketDirection,
) -> Option<PathExcursion> {
    if future.is_empty() || entry_price <= 0.0 || direction == MarketDirection::Range {
        return None;
    }
    let mut max_favorable_bps = 0.0_f64;
    let mut max_adverse_bps = 0.0_f64;
    for candle in future.iter().take(10) {
        let (favorable, adverse) = match direction {
            MarketDirection::Long => (
                (candle.high - entry_price) / entry_price * 10_000.0,
                (entry_price - candle.low) / entry_price * 10_000.0,
            ),
            MarketDirection::Short => (
                (entry_price - candle.low) / entry_price * 10_000.0,
                (candle.high - entry_price) / entry_price * 10_000.0,
            ),
            MarketDirection::Range => return None,
        };
        max_favorable_bps = max_favorable_bps.max(favorable);
        max_adverse_bps = max_adverse_bps.max(adverse);
    }
    let close = future.iter().take(10).last()?.close;
    let close_10m_bps = match direction {
        MarketDirection::Long => (close - entry_price) / entry_price * 10_000.0,
        MarketDirection::Short => (entry_price - close) / entry_price * 10_000.0,
        MarketDirection::Range => return None,
    };
    Some(PathExcursion {
        max_favorable_bps,
        max_adverse_bps,
        close_10m_bps,
    })
}

fn factor_slopes(
    previous: &MicrostructureWindowFeatures,
    current: &MicrostructureWindowFeatures,
    direction: MarketDirection,
) -> FactorSlopes {
    let sign = match direction {
        MarketDirection::Long => 1.0,
        MarketDirection::Short => -1.0,
        MarketDirection::Range => 0.0,
    };
    FactorSlopes {
        cvd_3m_support_per_min: factor_slope_per_minute(
            previous.cvd_delta_3m.map(|value| value * sign),
            current.cvd_delta_3m.map(|value| value * sign),
            5,
        ),
        oi_change_bps_per_min: factor_slope_per_minute(
            previous.oi_change_bps_5m,
            current.oi_change_bps_5m,
            5,
        ),
        depth_support_per_min: factor_slope_per_minute(
            previous.depth_imbalance.map(|value| value * sign),
            current.depth_imbalance.map(|value| value * sign),
            5,
        ),
    }
}

fn build_factor_trajectory_report(events: &[Event]) -> Vec<serde_json::Value> {
    let states = [
        StaircaseLifecycleState::Formation,
        StaircaseLifecycleState::Acceleration,
        StaircaseLifecycleState::Exhaustion,
        StaircaseLifecycleState::FirstBreak,
        StaircaseLifecycleState::Retest,
        StaircaseLifecycleState::SecondConfirmation,
    ];
    let mut report = Vec::new();
    for state in states {
        for direction in [MarketDirection::Long, MarketDirection::Short] {
            let group = events
                .iter()
                .filter(|event| event.state == state && event.direction == direction)
                .collect::<Vec<_>>();
            report.push(serde_json::json!({
                "state": state,
                "direction": direction,
                "fixed_10m_winners": trajectory_stats(group.iter().copied().filter(|event| event.label.fixed_10m_win)),
                "fixed_10m_losers": trajectory_stats(group.iter().copied().filter(|event| !event.label.fixed_10m_win)),
            }));
        }
    }
    report
}

fn trajectory_stats<'a>(events: impl Iterator<Item = &'a Event>) -> serde_json::Value {
    let events = events.collect::<Vec<_>>();
    serde_json::json!({
        "samples": events.len(),
        "cvd_3m_support_per_min": distribution(events.iter().filter_map(|event| event.slopes_5m.cvd_3m_support_per_min)),
        "oi_change_bps_per_min": distribution(events.iter().filter_map(|event| event.slopes_5m.oi_change_bps_per_min)),
        "depth_support_per_min": distribution(events.iter().filter_map(|event| event.slopes_5m.depth_support_per_min)),
    })
}

fn distribution(values: impl Iterator<Item = f64>) -> serde_json::Value {
    let mut values = values.filter(|value| value.is_finite()).collect::<Vec<_>>();
    values.sort_by(f64::total_cmp);
    let samples = values.len();
    let mean = (samples > 0).then(|| values.iter().sum::<f64>() / samples as f64);
    let median = (samples > 0).then(|| values[samples / 2]);
    let p75 = (samples > 0).then(|| values[((samples - 1) * 75).div_ceil(100)]);
    let p90 = (samples > 0).then(|| values[((samples - 1) * 90).div_ceil(100)]);
    serde_json::json!({"samples": samples, "mean": mean, "median": median, "p75": p75, "p90": p90})
}

fn factor_values(
    features: &MicrostructureWindowFeatures,
    price_change_5m: Option<f64>,
    direction: MarketDirection,
) -> FactorValues {
    let sign = match direction {
        MarketDirection::Long => 1.0,
        MarketDirection::Short => -1.0,
        MarketDirection::Range => 0.0,
    };
    FactorValues {
        cvd_3m_support: features.cvd_delta_3m.map(|value| value * sign),
        cvd_acceleration_support: features.cvd_acceleration.map(|value| value * sign),
        oi_change_bps: features.oi_change_bps_5m,
        depth_support: features.depth_imbalance.map(|value| value * sign),
        depth_change_support: features.depth_change_3m.map(|value| value * sign),
        price_cvd_divergence: price_change_5m
            .zip(features.cvd_delta_5m)
            .map(|(price, cvd)| {
                if price.signum() != cvd.signum() {
                    1.0
                } else {
                    0.0
                }
            }),
    }
}

#[derive(Debug, Clone, Copy)]
enum Factor {
    Cvd3m,
    CvdAcceleration,
    OiChange,
    Depth,
    DepthChange,
    PriceCvdDivergence,
}

impl Factor {
    const ALL: [Self; 6] = [
        Self::Cvd3m,
        Self::CvdAcceleration,
        Self::OiChange,
        Self::Depth,
        Self::DepthChange,
        Self::PriceCvdDivergence,
    ];

    fn label(self) -> &'static str {
        match self {
            Self::Cvd3m => "cvd_3m_support",
            Self::CvdAcceleration => "cvd_acceleration_support",
            Self::OiChange => "oi_change_bps",
            Self::Depth => "depth_support",
            Self::DepthChange => "depth_change_support",
            Self::PriceCvdDivergence => "price_cvd_divergence",
        }
    }

    fn value(self, factors: FactorValues) -> Option<f64> {
        match self {
            Self::Cvd3m => factors.cvd_3m_support,
            Self::CvdAcceleration => factors.cvd_acceleration_support,
            Self::OiChange => factors.oi_change_bps,
            Self::Depth => factors.depth_support,
            Self::DepthChange => factors.depth_change_support,
            Self::PriceCvdDivergence => factors.price_cvd_divergence,
        }
    }
}

fn split_result(
    state: StaircaseLifecycleState,
    direction: MarketDirection,
    variant: &str,
    events: &[&Event],
    split_ts: i64,
    predicate: impl Fn(&Event) -> bool,
) -> SplitResult {
    let mut discovery = Stats::default();
    let mut validation = Stats::default();
    for event in events.iter().copied().filter(|event| predicate(event)) {
        if event.ts < split_ts {
            discovery.record(event.label);
        } else {
            validation.record(event.label);
        }
    }
    let discovery_fixed_expectancy = discovery.fixed_expectancy();
    let validation_fixed_expectancy = validation.fixed_expectancy();
    let discovery_touch_expectancy = discovery.touch_expectancy();
    let validation_touch_expectancy = validation.touch_expectancy();
    let positive_fixed = discovery_fixed_expectancy.is_some_and(|value| value > 0.0)
        && validation_fixed_expectancy.is_some_and(|value| value > 0.0);
    let positive_touch = discovery_touch_expectancy.is_some_and(|value| value > 0.0)
        && validation_touch_expectancy.is_some_and(|value| value > 0.0);
    let sample_ready = discovery.samples + validation.samples >= 100 && validation.samples >= 30;
    let stable_fixed_candidate = sample_ready && positive_fixed;
    let stable_touch_candidate = sample_ready && positive_touch;
    let stable_candidate = stable_fixed_candidate || stable_touch_candidate;
    SplitResult {
        state,
        direction,
        variant: variant.to_string(),
        discovery,
        validation,
        discovery_fixed_expectancy,
        validation_fixed_expectancy,
        discovery_touch_expectancy,
        validation_touch_expectancy,
        stable_fixed_candidate,
        stable_touch_candidate,
        stable_candidate,
    }
}

fn quartiles(mut values: Vec<f64>) -> Option<(f64, f64)> {
    if values.len() < 20 {
        return None;
    }
    values.sort_by(f64::total_cmp);
    Some((values[values.len() / 4], values[values.len() * 3 / 4]))
}

fn price_change_bps(candles: &[Candle], index: usize, bars: usize) -> Option<f64> {
    let start = candles.get(index.checked_sub(bars)?)?.close;
    let end = candles.get(index)?.close;
    (start > 0.0).then_some((end - start) / start * 10_000.0)
}

fn binary_expectancy(win_rate: f64) -> f64 {
    win_rate * 0.8 - (1.0 - win_rate)
}

fn print_results(results: &[SplitResult]) {
    println!("state transition baselines:");
    for result in results.iter().filter(|result| result.variant == "baseline") {
        println!(
            "  {:?}/{:?}: discovery n={} fixed={:.2}% touchE={} | validation n={} fixed={:.2}% touchE={}",
            result.state,
            result.direction,
            result.discovery.samples,
            result.discovery.fixed_win_rate().unwrap_or(0.0) * 100.0,
            fmt_expectancy(result.discovery_touch_expectancy),
            result.validation.samples,
            result.validation.fixed_win_rate().unwrap_or(0.0) * 100.0,
            fmt_expectancy(result.validation_touch_expectancy),
        );
    }
    println!("stable fixed-10m candidates:");
    for result in results
        .iter()
        .filter(|result| result.stable_fixed_candidate)
    {
        println!(
            "  {:?}/{:?} {} | discovery n={} fixedE={} touchE={} | validation n={} fixedE={} touchE={}",
            result.state,
            result.direction,
            result.variant,
            result.discovery.samples,
            fmt_expectancy(result.discovery_fixed_expectancy),
            fmt_expectancy(result.discovery_touch_expectancy),
            result.validation.samples,
            fmt_expectancy(result.validation_fixed_expectancy),
            fmt_expectancy(result.validation_touch_expectancy),
        );
    }
    println!("stable first-touch candidates:");
    for result in results
        .iter()
        .filter(|result| result.stable_touch_candidate)
    {
        println!(
            "  {:?}/{:?} {} | discovery n={} touchE={} | validation n={} touchE={}",
            result.state,
            result.direction,
            result.variant,
            result.discovery.samples,
            fmt_expectancy(result.discovery_touch_expectancy),
            result.validation.samples,
            fmt_expectancy(result.validation_touch_expectancy),
        );
    }
}

fn fmt_expectancy(value: Option<f64>) -> String {
    value.map_or_else(|| "n/a".to_string(), |value| format!("{value:+.3}R"))
}
