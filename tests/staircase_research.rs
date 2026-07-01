use chrono::{TimeZone, Timelike, Utc};
use trading_system::{
    alpha::{AlphaRegistry, AlphaRuleId},
    backtest::{BacktestCacheKey, BacktestSeriesCache},
    config::Config,
    features::engine::{build_staircase_snapshot, build_supertrend_snapshot},
    research::microstructure::{
        DirectionalMicrostructureFactors, HistoricalMicrostructureCache, directional_factors,
    },
    types::{Candle, FeatureSnapshot, MarketDirection, StaircasePhase, StaircaseSnapshot},
};

#[derive(Clone)]
struct MicroSignalRecord {
    source_index: usize,
    source_len: usize,
    directional_win: bool,
    touch: TouchOutcome,
    factors: DirectionalMicrostructureFactors,
}

#[derive(Default)]
struct Stats {
    samples: usize,
    directional_wins: usize,
    touch_wins: usize,
    touch_losses: usize,
    first_half_samples: usize,
    first_half_wins: usize,
    second_half_samples: usize,
    second_half_wins: usize,
}

impl Stats {
    fn record(
        &mut self,
        source_index: usize,
        source_len: usize,
        directional_win: bool,
        touch: TouchOutcome,
    ) {
        self.samples += 1;
        self.directional_wins += directional_win as usize;
        self.touch_wins += (touch == TouchOutcome::Win) as usize;
        self.touch_losses += (touch == TouchOutcome::Loss) as usize;
        if source_index < source_len / 2 {
            self.first_half_samples += 1;
            self.first_half_wins += directional_win as usize;
        } else {
            self.second_half_samples += 1;
            self.second_half_wins += directional_win as usize;
        }
    }

    fn print(&self, label: &str) {
        let fixed_win_rate = ratio(self.directional_wins, self.samples);
        let resolved = self.touch_wins + self.touch_losses;
        let touch_win_rate = ratio(self.touch_wins, resolved);
        let expectancy = touch_win_rate * 0.8 - (1.0 - touch_win_rate);
        println!(
            "{label}: samples={} | 10m胜率={:.2}% | 0.8R先于-1R={:.2}% resolved={} | 期望={:+.3}R | 前半={}/{}({:.2}%) | 后半={}/{}({:.2}%)",
            self.samples,
            fixed_win_rate * 100.0,
            touch_win_rate * 100.0,
            resolved,
            expectancy,
            self.first_half_wins,
            self.first_half_samples,
            ratio(self.first_half_wins, self.first_half_samples) * 100.0,
            self.second_half_wins,
            self.second_half_samples,
            ratio(self.second_half_wins, self.second_half_samples) * 100.0,
        );
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TouchOutcome {
    Win,
    Loss,
    Timeout,
}

#[derive(Clone)]
struct ResearchRecord {
    source_index: usize,
    source_len: usize,
    snapshot: StaircaseSnapshot,
    directional_win: bool,
    touch: TouchOutcome,
    session: &'static str,
    volume_ratio_20: f64,
    directional_bar_bps: f64,
}

#[test]
#[ignore = "large local-cache research run"]
fn staircase_large_sample_research() {
    let cache = BacktestSeriesCache::new(".cache/backtest");
    let key = BacktestCacheKey::new("futures", "BTCUSDT", Some("PERPETUAL"), "1m");
    let candles = cache
        .load_recent_candles(&key, 500_000)
        .expect("load futures 1m cache")
        .expect("futures 1m cache must exist");
    assert!(candles.len() >= 100_000, "large sample cache is required");

    let mut config = Config::default();
    config.alpha.research = vec![
        AlphaRuleId::SseLongCont.label().to_string(),
        AlphaRuleId::SseShortBreak.label().to_string(),
    ];
    let registry = AlphaRegistry::research_from_config(&config);
    let mut long_stats = Stats::default();
    let mut short_stats = Stats::default();
    let mut last_long_signal_index: Option<usize> = None;
    let mut last_short_signal_index: Option<usize> = None;

    for index in 100..candles.len().saturating_sub(10) {
        let history = &candles[index.saturating_sub(99)..=index];
        let supertrend = build_supertrend_snapshot(history, 10, 3.0);
        let staircase = build_staircase_snapshot(history, &supertrend);
        let features = FeatureSnapshot {
            ts: candles[index].close_time,
            supertrend_1m: supertrend,
            staircase,
            ..FeatureSnapshot::default()
        };
        let candidates = registry.evaluate_candidates(&features);
        let long_match = candidates
            .iter()
            .any(|candidate| candidate.rule_id == AlphaRuleId::SseLongCont && candidate.matched);
        let short_match = candidates
            .iter()
            .any(|candidate| candidate.rule_id == AlphaRuleId::SseShortBreak && candidate.matched);

        if long_match && last_long_signal_index.is_none_or(|previous| index >= previous + 10) {
            record_signal(&mut long_stats, &candles, index, MarketDirection::Long);
            last_long_signal_index = Some(index);
        }
        if short_match && last_short_signal_index.is_none_or(|previous| index >= previous + 10) {
            record_signal(&mut short_stats, &candles, index, MarketDirection::Short);
            last_short_signal_index = Some(index);
        }
    }

    println!(
        "数据量={}根已收1mK，每规则按10分钟持有期去重",
        candles.len()
    );
    long_stats.print(AlphaRuleId::SseLongCont.label());
    short_stats.print(AlphaRuleId::SseShortBreak.label());
    assert!(
        long_stats.samples > 0,
        "long rule should produce research samples"
    );
    assert!(
        short_stats.samples > 0,
        "short rule should produce research samples"
    );
}

#[test]
#[ignore = "large local-cache parameter mining run"]
fn staircase_parameter_grid_research() {
    let candles = load_cached_candles();
    let (long_records, short_records) = collect_phase_records(&candles);
    let mut long_results = Vec::new();
    for quality in [60, 70, 80, 90] {
        for pushes in [3, 4] {
            for min_retrace in [0.02, 0.05, 0.08, 0.10] {
                for max_retrace in [0.08, 0.12, 0.18] {
                    if min_retrace >= max_retrace {
                        continue;
                    }
                    for max_base in [3, 5, 8] {
                        for max_extension in [40.0, 80.0, 120.0, 200.0] {
                            for min_impulse in [40.0, 80.0, 120.0] {
                                let stats = stats_for(
                                    &long_records,
                                    |snapshot| {
                                        snapshot.quality_score >= quality
                                            && snapshot.push_count >= pushes
                                            && snapshot.pullback_retrace.is_some_and(|value| {
                                                value >= min_retrace && value <= max_retrace
                                            })
                                            && snapshot.base_bars <= max_base
                                            && snapshot
                                                .peak_supertrend_distance_bps
                                                .is_some_and(|value| value <= max_extension)
                                            && snapshot.impulse_bps >= min_impulse
                                    },
                                    None,
                                );
                                if stats.samples >= 100 {
                                    long_results.push((
                                        touch_expectancy(&stats),
                                        format!(
                                            "q{quality} push{pushes} retrace={min_retrace:.2}-{max_retrace:.2} base<={max_base} ext<={max_extension:.0} impulse>={min_impulse:.0}"
                                        ),
                                        stats,
                                    ));
                                }
                            }
                        }
                    }
                }
            }
        }
    }
    let mut short_results = Vec::new();
    for quality in [60, 70, 80, 90] {
        for pushes in [3, 4] {
            for min_retrace in [0.15, 0.25, 0.35, 0.45] {
                for min_extension in [25.0, 50.0, 100.0, 150.0, 250.0] {
                    for max_base in [3, 5, 8, 12] {
                        for min_impulse in [40.0, 80.0, 120.0, 200.0] {
                            let stats = stats_for(
                                &short_records,
                                |snapshot| {
                                    snapshot.quality_score >= quality
                                        && snapshot.push_count >= pushes
                                        && snapshot
                                            .pullback_retrace
                                            .is_some_and(|value| value >= min_retrace)
                                        && snapshot
                                            .peak_supertrend_distance_bps
                                            .is_some_and(|value| value >= min_extension)
                                        && snapshot.base_bars <= max_base
                                        && snapshot.impulse_bps >= min_impulse
                                },
                                None,
                            );
                            if stats.samples >= 100 {
                                short_results.push((
                                    touch_expectancy(&stats),
                                    format!(
                                        "q{quality} push{pushes} retrace>={min_retrace:.2} base<={max_base} ext>={min_extension:.0} impulse>={min_impulse:.0}"
                                    ),
                                    stats,
                                ));
                            }
                        }
                    }
                }
            }
        }
    }
    print_top("LONG", &mut long_results);
    print_top("SHORT", &mut short_results);
}

#[test]
#[ignore = "large local-cache event-contract mining run"]
fn staircase_event_contract_grid_research() {
    let candles = load_cached_candles();
    let (long_records, short_records) = collect_phase_records(&candles);
    let sessions: [Option<&str>; 5] = [
        None,
        Some("asia"),
        Some("europe"),
        Some("us"),
        Some("late_us"),
    ];
    let mut long_results = Vec::new();
    for session in sessions {
        for min_volume in [0.0, 1.0, 1.25, 1.5, 2.0] {
            for min_bar_bps in [-5.0, 0.0, 3.0, 6.0] {
                for max_retrace in [0.08, 0.12, 0.18] {
                    for max_base in [3, 5, 8] {
                        for max_extension in [40.0, 80.0, 120.0] {
                            for min_impulse in [40.0, 80.0, 120.0] {
                                let stats = stats_for(
                                    &long_records,
                                    |snapshot| {
                                        snapshot
                                            .pullback_retrace
                                            .is_some_and(|value| value <= max_retrace)
                                            && snapshot.base_bars <= max_base
                                            && snapshot
                                                .peak_supertrend_distance_bps
                                                .is_some_and(|value| value <= max_extension)
                                            && snapshot.impulse_bps >= min_impulse
                                    },
                                    Some((session, min_volume, min_bar_bps)),
                                );
                                if stats.samples >= 100 {
                                    long_results.push((
                                        split_rank(&stats),
                                        format!(
                                            "session={} vol>={min_volume:.2} bar>={min_bar_bps:.0} retrace<={max_retrace:.2} base<={max_base} ext<={max_extension:.0} impulse>={min_impulse:.0}",
                                            session.unwrap_or("all")
                                        ),
                                        stats,
                                    ));
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    let mut short_results = Vec::new();
    for session in sessions {
        for min_volume in [0.0, 1.0, 1.25, 1.5, 2.0] {
            for min_bar_bps in [0.0, 3.0, 6.0, 10.0, 15.0] {
                for max_base in [3, 5, 8, 12] {
                    for max_break_age in [0, 1, 2] {
                        for min_extension in [25.0, 50.0, 100.0, 150.0] {
                            for min_impulse in [40.0, 80.0, 120.0] {
                                let stats = stats_for(
                                    &short_records,
                                    |snapshot| {
                                        snapshot.base_bars <= max_base
                                            && snapshot
                                                .breakdown_age_bars
                                                .is_some_and(|age| age <= max_break_age)
                                            && snapshot
                                                .peak_supertrend_distance_bps
                                                .is_some_and(|value| value >= min_extension)
                                            && snapshot.impulse_bps >= min_impulse
                                    },
                                    Some((session, min_volume, min_bar_bps)),
                                );
                                if stats.samples >= 80 {
                                    short_results.push((
                                        split_rank(&stats),
                                        format!(
                                            "session={} vol>={min_volume:.2} downbar>={min_bar_bps:.0} base<={max_base} breakAge<={max_break_age} ext>={min_extension:.0} impulse>={min_impulse:.0}",
                                            session.unwrap_or("all")
                                        ),
                                        stats,
                                    ));
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    print_top_fixed("LONG EVENT", &mut long_results);
    print_top_fixed("SHORT EVENT", &mut short_results);
}

#[test]
#[ignore = "90-day historical microstructure ablation run"]
fn staircase_microstructure_90d_research() {
    let candles = load_cached_candles();
    let microstructure = HistoricalMicrostructureCache::load_jsonl(
        ".cache/research/microstructure_BTCUSDT_1m_90d.jsonl",
    )
    .expect("load 90-day microstructure cache");
    let first_ts = microstructure
        .records()
        .first()
        .expect("non-empty cache")
        .ts;
    let last_ts = microstructure.records().last().expect("non-empty cache").ts;
    let start_index = candles
        .partition_point(|candle| candle.close_time < first_ts)
        .max(100);
    let end_index = candles.partition_point(|candle| candle.open_time <= last_ts);
    let period_len = end_index.saturating_sub(start_index);

    let mut config = Config::default();
    config.alpha.research = vec![
        AlphaRuleId::SseLongCont.label().to_string(),
        AlphaRuleId::SseShortBreak.label().to_string(),
    ];
    let registry = AlphaRegistry::research_from_config(&config);
    let mut long_signals = Vec::new();
    let mut short_signals = Vec::new();
    let mut last_long_index = None;
    let mut last_short_index = None;

    for index in start_index..end_index.min(candles.len().saturating_sub(10)) {
        let history = &candles[index - 99..=index];
        let supertrend = build_supertrend_snapshot(history, 10, 3.0);
        let features = FeatureSnapshot {
            ts: candles[index].close_time,
            supertrend_1m: supertrend.clone(),
            staircase: build_staircase_snapshot(history, &supertrend),
            ..FeatureSnapshot::default()
        };
        let candidates = registry.evaluate_candidates(&features);
        for (rule_id, direction, previous, output) in [
            (
                AlphaRuleId::SseLongCont,
                MarketDirection::Long,
                &mut last_long_index,
                &mut long_signals,
            ),
            (
                AlphaRuleId::SseShortBreak,
                MarketDirection::Short,
                &mut last_short_index,
                &mut short_signals,
            ),
        ] {
            let matched = candidates
                .iter()
                .any(|candidate| candidate.rule_id == rule_id && candidate.matched);
            if !matched || previous.is_some_and(|last| index < last + 10) {
                continue;
            }
            let Some(micro) = microstructure.asof(candles[index].close_time, 120_000) else {
                continue;
            };
            let entry = candles[index].close;
            let settlement = candles[index + 10].close;
            output.push(MicroSignalRecord {
                source_index: index - start_index,
                source_len: period_len,
                directional_win: match direction {
                    MarketDirection::Long => settlement > entry,
                    MarketDirection::Short => settlement < entry,
                    MarketDirection::Range => false,
                },
                touch: first_touch(&candles[index + 1..=index + 10], entry, direction),
                factors: directional_factors(micro, direction),
            });
            *previous = Some(index);
        }
    }

    let variants: [(&str, fn(&DirectionalMicrostructureFactors) -> bool); 18] = [
        ("baseline", |_| true),
        ("cvd_aligned", |f| f.cvd_aligned == Some(true)),
        ("oi_expanding", |f| f.oi_expanding == Some(true)),
        ("oi_contracting", |f| f.oi_contracting == Some(true)),
        ("depth_aligned", |f| f.depth_aligned == Some(true)),
        ("cvd+oi_expanding", |f| {
            f.cvd_aligned == Some(true) && f.oi_expanding == Some(true)
        }),
        ("cvd+oi_contracting", |f| {
            f.cvd_aligned == Some(true) && f.oi_contracting == Some(true)
        }),
        ("cvd+depth", |f| {
            f.cvd_aligned == Some(true) && f.depth_aligned == Some(true)
        }),
        ("cvd+depth+oi_expanding", |f| {
            f.cvd_aligned == Some(true)
                && f.depth_aligned == Some(true)
                && f.oi_expanding == Some(true)
        }),
        ("liquidation_aligned", |f| {
            f.liquidation_aligned == Some(true)
        }),
        ("cvd_support>=10%", |f| {
            f.directional_cvd_imbalance
                .is_some_and(|value| value >= 0.10)
        }),
        ("cvd_support>=20%", |f| {
            f.directional_cvd_imbalance
                .is_some_and(|value| value >= 0.20)
        }),
        ("depth_support>=5%", |f| {
            f.directional_depth_imbalance
                .is_some_and(|value| value >= 0.05)
        }),
        ("depth_support>=10%", |f| {
            f.directional_depth_imbalance
                .is_some_and(|value| value >= 0.10)
        }),
        ("cvd10+depth5", |f| {
            f.directional_cvd_imbalance
                .is_some_and(|value| value >= 0.10)
                && f.directional_depth_imbalance
                    .is_some_and(|value| value >= 0.05)
        }),
        ("oi_expand>=2bps", |f| {
            f.oi_change_bps.is_some_and(|value| value >= 2.0)
        }),
        ("oi_contract>=2bps", |f| {
            f.oi_change_bps.is_some_and(|value| value <= -2.0)
        }),
        ("cvd10+oi_contract2", |f| {
            f.directional_cvd_imbalance
                .is_some_and(|value| value >= 0.10)
                && f.oi_change_bps.is_some_and(|value| value <= -2.0)
        }),
    ];
    let mut artifact = serde_json::Map::new();
    artifact.insert("period_start_ms".into(), first_ts.into());
    artifact.insert("period_end_ms".into(), last_ts.into());
    artifact.insert("microstructure_minutes".into(), microstructure.len().into());

    for (label, signals) in [("long", &long_signals), ("short", &short_signals)] {
        println!("{label} microstructure ablation:");
        let mut rows = Vec::new();
        for (variant, predicate) in variants {
            let stats = micro_stats(signals, predicate);
            print_micro_stats(variant, &stats);
            rows.push(stats_json(variant, &stats));
        }
        artifact.insert(label.into(), rows.into());
    }
    artifact.insert(
        "notes".into(),
        serde_json::json!([
            "research only; no live or paper promotion",
            "missing factor data is excluded, never filled with zero",
            "liquidation coverage comes only from the local event tape"
        ]),
    );
    std::fs::create_dir_all("artifacts/research_runs").expect("create artifact dir");
    std::fs::write(
        "artifacts/research_runs/2026-06-29-staircase-microstructure-90d.json",
        serde_json::to_vec_pretty(&serde_json::Value::Object(artifact)).unwrap(),
    )
    .expect("write research artifact");
}

fn micro_stats(
    records: &[MicroSignalRecord],
    predicate: impl Fn(&DirectionalMicrostructureFactors) -> bool,
) -> Stats {
    let mut stats = Stats::default();
    for record in records.iter().filter(|record| predicate(&record.factors)) {
        stats.record(
            record.source_index,
            record.source_len,
            record.directional_win,
            record.touch,
        );
    }
    stats
}

fn print_micro_stats(label: &str, stats: &Stats) {
    let resolved = stats.touch_wins + stats.touch_losses;
    let fixed = ratio(stats.directional_wins, stats.samples);
    let touch = ratio(stats.touch_wins, resolved);
    let expectancy = (resolved > 0).then(|| touch * 0.8 - (1.0 - touch));
    println!(
        "  {label}: n={} fixed={:.2}% first={:.2}% second={:.2}% touch={:.2}% resolved={} E={}",
        stats.samples,
        fixed * 100.0,
        ratio(stats.first_half_wins, stats.first_half_samples) * 100.0,
        ratio(stats.second_half_wins, stats.second_half_samples) * 100.0,
        touch * 100.0,
        resolved,
        expectancy.map_or_else(|| "n/a".to_string(), |value| format!("{value:+.3}R")),
    );
}

fn stats_json(label: &str, stats: &Stats) -> serde_json::Value {
    let resolved = stats.touch_wins + stats.touch_losses;
    let touch = ratio(stats.touch_wins, resolved);
    serde_json::json!({
        "variant": label,
        "samples": stats.samples,
        "fixed_10m_win_rate": ratio(stats.directional_wins, stats.samples),
        "first_half_win_rate": ratio(stats.first_half_wins, stats.first_half_samples),
        "second_half_win_rate": ratio(stats.second_half_wins, stats.second_half_samples),
        "touch_resolved": resolved,
        "touch_win_rate": touch,
        "touch_expectancy_r": (resolved > 0).then(|| touch * 0.8 - (1.0 - touch)),
    })
}

fn load_cached_candles() -> Vec<Candle> {
    BacktestSeriesCache::new(".cache/backtest")
        .load_recent_candles(
            &BacktestCacheKey::new("futures", "BTCUSDT", Some("PERPETUAL"), "1m"),
            500_000,
        )
        .expect("load futures 1m cache")
        .expect("futures 1m cache must exist")
}

fn collect_phase_records(candles: &[Candle]) -> (Vec<ResearchRecord>, Vec<ResearchRecord>) {
    let mut longs = Vec::new();
    let mut shorts = Vec::new();
    let mut previous_phase = StaircasePhase::None;
    for index in 100..candles.len().saturating_sub(10) {
        let history = &candles[index.saturating_sub(99)..=index];
        let supertrend = build_supertrend_snapshot(history, 10, 3.0);
        let snapshot = build_staircase_snapshot(history, &supertrend);
        if snapshot.phase != previous_phase {
            if snapshot.phase == StaircasePhase::Continuation {
                longs.push(research_record(
                    candles,
                    index,
                    snapshot.clone(),
                    MarketDirection::Long,
                ));
            } else if snapshot.phase == StaircasePhase::Breakdown {
                shorts.push(research_record(
                    candles,
                    index,
                    snapshot.clone(),
                    MarketDirection::Short,
                ));
            }
        }
        previous_phase = snapshot.phase;
    }
    (longs, shorts)
}

fn research_record(
    candles: &[Candle],
    index: usize,
    snapshot: StaircaseSnapshot,
    direction: MarketDirection,
) -> ResearchRecord {
    let entry = candles[index].close;
    let settlement = candles[index + 10].close;
    let directional_win = match direction {
        MarketDirection::Long => settlement > entry,
        MarketDirection::Short => settlement < entry,
        MarketDirection::Range => false,
    };
    let volume_ratio_20 = snapshot.trigger_volume_ratio_20;
    let raw_bar_bps = snapshot.trigger_bar_return_bps;
    ResearchRecord {
        source_index: index,
        source_len: candles.len(),
        snapshot,
        directional_win,
        touch: first_touch(&candles[index + 1..=index + 10], entry, direction),
        session: session_bucket(candles[index].close_time),
        volume_ratio_20,
        directional_bar_bps: match direction {
            MarketDirection::Long => raw_bar_bps,
            MarketDirection::Short => -raw_bar_bps,
            MarketDirection::Range => 0.0,
        },
    }
}

fn stats_for(
    records: &[ResearchRecord],
    predicate: impl Fn(&StaircaseSnapshot) -> bool,
    market_filter: Option<(Option<&str>, f64, f64)>,
) -> Stats {
    let mut stats = Stats::default();
    for record in records.iter().filter(|record| {
        predicate(&record.snapshot)
            && market_filter.is_none_or(|(session, min_volume, min_bar_bps)| {
                session.is_none_or(|session| record.session == session)
                    && record.volume_ratio_20 >= min_volume
                    && record.directional_bar_bps >= min_bar_bps
            })
    }) {
        stats.record(
            record.source_index,
            record.source_len,
            record.directional_win,
            record.touch,
        );
    }
    stats
}

fn touch_expectancy(stats: &Stats) -> f64 {
    let resolved = stats.touch_wins + stats.touch_losses;
    let win_rate = ratio(stats.touch_wins, resolved);
    win_rate * 0.8 - (1.0 - win_rate)
}

fn split_rank(stats: &Stats) -> (i64, i64) {
    let first = ratio(stats.first_half_wins, stats.first_half_samples);
    let second = ratio(stats.second_half_wins, stats.second_half_samples);
    let overall = ratio(stats.directional_wins, stats.samples);
    (
        (first.min(second) * 1_000_000.0) as i64,
        (overall * 1_000_000.0) as i64,
    )
}

fn print_top(label: &str, results: &mut [(f64, String, Stats)]) {
    results.sort_by(|left, right| right.0.total_cmp(&left.0));
    println!("{label} top candidates:");
    for (expectancy, parameters, stats) in results.iter().take(12) {
        println!(
            "  E={expectancy:+.3}R samples={} fixed={:.2}% first={:.2}% second={:.2}% | {parameters}",
            stats.samples,
            ratio(stats.directional_wins, stats.samples) * 100.0,
            ratio(stats.first_half_wins, stats.first_half_samples) * 100.0,
            ratio(stats.second_half_wins, stats.second_half_samples) * 100.0,
        );
    }
}

fn print_top_fixed(label: &str, results: &mut [((i64, i64), String, Stats)]) {
    results.sort_by(|left, right| right.0.cmp(&left.0));
    println!("{label} robust candidates:");
    for (_, parameters, stats) in results.iter().take(12) {
        let win_rate = ratio(stats.directional_wins, stats.samples);
        println!(
            "  E={:+.3}R samples={} fixed={:.2}% first={:.2}% second={:.2}% | {parameters}",
            win_rate * 0.8 - (1.0 - win_rate),
            stats.samples,
            win_rate * 100.0,
            ratio(stats.first_half_wins, stats.first_half_samples) * 100.0,
            ratio(stats.second_half_wins, stats.second_half_samples) * 100.0,
        );
    }
}

fn session_bucket(ts_ms: i64) -> &'static str {
    let Some(ts) = Utc.timestamp_millis_opt(ts_ms).single() else {
        return "unknown";
    };
    match ts.hour() {
        0..=7 => "asia",
        8..=12 => "europe",
        13..=20 => "us",
        21..=23 => "late_us",
        _ => "unknown",
    }
}

fn record_signal(stats: &mut Stats, candles: &[Candle], index: usize, direction: MarketDirection) {
    let entry = candles[index].close;
    let settlement = candles[index + 10].close;
    let directional_win = match direction {
        MarketDirection::Long => settlement > entry,
        MarketDirection::Short => settlement < entry,
        MarketDirection::Range => false,
    };
    stats.record(
        index,
        candles.len(),
        directional_win,
        first_touch(&candles[index + 1..=index + 10], entry, direction),
    );
}

fn first_touch(candles: &[Candle], entry: f64, direction: MarketDirection) -> TouchOutcome {
    let risk = 10.0 / 10_000.0;
    let reward = 8.0 / 10_000.0;
    let (target, stop) = match direction {
        MarketDirection::Long => (entry * (1.0 + reward), entry * (1.0 - risk)),
        MarketDirection::Short => (entry * (1.0 - reward), entry * (1.0 + risk)),
        MarketDirection::Range => return TouchOutcome::Timeout,
    };
    for candle in candles {
        let hit_target = match direction {
            MarketDirection::Long => candle.high >= target,
            MarketDirection::Short => candle.low <= target,
            MarketDirection::Range => false,
        };
        let hit_stop = match direction {
            MarketDirection::Long => candle.low <= stop,
            MarketDirection::Short => candle.high >= stop,
            MarketDirection::Range => false,
        };
        if hit_stop {
            return TouchOutcome::Loss;
        }
        if hit_target {
            return TouchOutcome::Win;
        }
    }
    TouchOutcome::Timeout
}

fn ratio(numerator: usize, denominator: usize) -> f64 {
    if denominator == 0 {
        0.0
    } else {
        numerator as f64 / denominator as f64
    }
}
