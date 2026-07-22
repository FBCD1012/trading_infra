use anyhow::Context;
use std::path::PathBuf;
use trading_system::{
    app,
    backtest::{self, BacktestEntryMode},
    config::Config,
    daily_report,
    governance::{self, GovernanceThresholds},
    liquidity::runtime,
    ops_report, optimization, replay,
    research::{
        alpha_context, cross_market_probability, microstructure_edge, microstructure_freeze,
        three_state_backtest,
    },
    risk_report, ruleset, slo,
    strategy::liquidity_link::StrategyLiquidityLink,
    trade_sim,
};

use super::cli::*;

pub(super) fn load_required_config(path: &str) -> anyhow::Result<Config> {
    Config::load(path).with_context(|| format!("failed to load config {path}"))
}

pub(super) async fn dispatch(command: Command) -> anyhow::Result<()> {
    match command {
        Command::Run {
            config,
            dry_run,
            liquidity_snapshot_url,
            quiet_startup,
        } => {
            let mut config = load_required_config(&config)?;
            if dry_run {
                config.dry_run = true;
            }
            let liquidity_link = liquidity_snapshot_url
                .map(StrategyLiquidityLink::http)
                .unwrap_or_else(StrategyLiquidityLink::disabled);
            app::run(config, liquidity_link, quiet_startup).await?;
        }
        Command::Liquidity {
            config,
            watch,
            output,
            interval_secs,
            interval_ms,
        } => {
            validate_liquidity_output_mode(watch, output)?;
            let config = load_required_config(&config)?;
            if watch {
                let refresh_interval_ms = interval_secs
                    .map(|secs| secs.saturating_mul(1_000))
                    .unwrap_or(interval_ms);
                match output {
                    LiquidityOutputMode::Text => {
                        runtime::watch_liquidity(config, refresh_interval_ms).await?
                    }
                    LiquidityOutputMode::JsonStream => {
                        runtime::watch_liquidity_json_stream(config, refresh_interval_ms).await?
                    }
                    LiquidityOutputMode::LatencyJsonStream => {
                        runtime::watch_liquidity_latency_json_stream(config, refresh_interval_ms)
                            .await?
                    }
                    LiquidityOutputMode::Json => unreachable!("validated above"),
                }
            } else {
                match output {
                    LiquidityOutputMode::Text => runtime::print_liquidity_once(config).await?,
                    LiquidityOutputMode::Json => runtime::print_liquidity_json_once(config).await?,
                    LiquidityOutputMode::JsonStream => {
                        anyhow::bail!("`--output json-stream` 只能与 `--watch` 一起使用")
                    }
                    LiquidityOutputMode::LatencyJsonStream => {
                        anyhow::bail!("`--output latency-json-stream` 只能与 `--watch` 一起使用")
                    }
                }
            }
        }
        Command::LiquidityServe {
            config,
            bind,
            interval_ms,
        } => {
            let config = load_required_config(&config)?;
            runtime::serve_liquidity(config, bind, interval_ms).await?;
        }
        Command::PolymarketProbability {
            config,
            asset_ids,
            output,
        } => {
            let config = load_required_config(&config)
                .with_context(|| format!("failed to load Polymarket config {config}"))?;
            app::run_polymarket_probability_collector(config, asset_ids, output).await?;
        }
        Command::CrossMarketProbabilityReport { config, path } => {
            let config = load_required_config(&config)?;
            let path = path.unwrap_or_else(|| {
                PathBuf::from(&config.cross_market_probability.signals_csv_path)
            });
            let report = cross_market_probability::build_report(&path)?;
            println!("{}", cross_market_probability::format_report(&report));
        }
        Command::Backtest {
            config,
            limit,
            horizons,
            entry_mode,
        } => {
            let config = load_required_config(&config)?;
            let report = backtest::run_recent_binance_backtest_with_entry_mode(
                &config,
                limit,
                horizons,
                entry_mode.into(),
            )
            .await?;
            println!("{}", backtest::format_backtest_report(&report));
        }
        Command::Optimize {
            config,
            limit,
            horizon,
            payout_odds,
            min_samples,
            min_win_rate,
            entry_mode,
        } => {
            let config = load_required_config(&config)?;
            let backtest_report = backtest::run_recent_binance_backtest_with_entry_mode(
                &config,
                limit,
                vec![horizon],
                entry_mode.into(),
            )
            .await?;
            println!("{}", backtest::format_backtest_report(&backtest_report));
            let optimization_config = optimization::OptimizationConfig {
                horizon_minutes: horizon,
                payout_odds,
                min_samples,
                min_net_win_rate: min_win_rate,
                min_payout_expectancy: 0.0,
            };
            let optimization_report =
                optimization::optimize_report(&backtest_report, optimization_config);
            println!(
                "{}",
                optimization::format_optimization_report(&optimization_report, optimization_config)
            );
        }
        Command::Ruleset { command } => match command {
            RulesetCommand::Validate {
                config,
                mode,
                limit,
                horizons,
                payout_odds,
                max_hold,
                risk_bps,
                payout_r,
                split_halves,
                min_samples,
                min_win_rate,
                cache_dir,
                refresh_cache,
            } => {
                let config = load_required_config(&config)?;
                let max_trade_sim_hold = max_hold.iter().copied().max().unwrap_or(30);
                let backtest_horizons = match mode {
                    RulesetValidationMode::Direction => horizons.clone(),
                    RulesetValidationMode::TradeSim | RulesetValidationMode::TradeSimGrid => {
                        vec![max_trade_sim_hold]
                    }
                };
                let backtest_report =
                    backtest::run_recent_binance_backtest_with_entry_mode_and_cache(
                        &config,
                        limit,
                        backtest_horizons,
                        BacktestEntryMode::StructureEntry,
                        Some(backtest::BacktestCacheOptions {
                            cache_dir: cache_dir.clone(),
                            refresh: refresh_cache,
                        }),
                    )
                    .await?;
                println!("{}", backtest::format_backtest_report(&backtest_report));
                match mode {
                    RulesetValidationMode::Direction => {
                        let ruleset_config = ruleset::RulesetConfig {
                            horizons_minutes: horizons,
                            payout_odds,
                            min_samples,
                            min_win_rate,
                            min_payout_expectancy: 0.0,
                        };
                        let ruleset_report =
                            ruleset::validate_rulesets(&backtest_report, ruleset_config.clone());
                        println!(
                            "{}",
                            ruleset::format_ruleset_report(&ruleset_report, &ruleset_config)
                        );
                    }
                    RulesetValidationMode::TradeSim => {
                        let plan = backtest::planned_recent_backtest_fetches(
                            &config,
                            limit,
                            &[max_trade_sim_hold],
                        );
                        let cache = backtest::BacktestSeriesCache::new(&cache_dir);
                        let key = backtest::BacktestCacheKey::new(
                            "futures",
                            &config.futures_pair,
                            Some(&config.futures_contract_type),
                            "1m",
                        );
                        let futures_1m = cache
                            .load_recent_candles(&key, plan.futures_1m_limit)?
                            .ok_or_else(|| anyhow::anyhow!("missing futures 1m backtest cache"))?;
                        let trade_sim_config = trade_sim::TradeSimConfig {
                            max_hold_minutes: max_trade_sim_hold,
                            risk_bps: risk_bps.first().copied().unwrap_or(13.0),
                            payout_r,
                            min_samples,
                            min_win_rate,
                        };
                        let sim = trade_sim::simulate_trades(
                            &backtest_report,
                            &futures_1m,
                            trade_sim_config,
                        );
                        let validation = trade_sim::validate_trade_sim_rulesets(
                            &sim,
                            trade_sim::TradeSimRulesetValidationConfig {
                                rule_ids: Vec::new(),
                                split_halves,
                                min_samples,
                                min_win_rate,
                            },
                        );
                        println!(
                            "{}",
                            trade_sim::format_trade_sim_ruleset_validation_report(&validation)
                        );
                    }
                    RulesetValidationMode::TradeSimGrid => {
                        let plan = backtest::planned_recent_backtest_fetches(
                            &config,
                            limit,
                            &[max_trade_sim_hold],
                        );
                        let cache = backtest::BacktestSeriesCache::new(&cache_dir);
                        let key = backtest::BacktestCacheKey::new(
                            "futures",
                            &config.futures_pair,
                            Some(&config.futures_contract_type),
                            "1m",
                        );
                        let futures_1m = cache
                            .load_recent_candles(&key, plan.futures_1m_limit)?
                            .ok_or_else(|| anyhow::anyhow!("missing futures 1m backtest cache"))?;
                        let validation = trade_sim::validate_trade_sim_ruleset_grid(
                            &backtest_report,
                            &futures_1m,
                            trade_sim::TradeSimRulesetGridValidationConfig {
                                risk_bps_values: risk_bps,
                                max_hold_values: max_hold,
                                payout_r,
                                rule_ids: Vec::new(),
                                split_halves,
                                min_samples,
                                min_win_rate,
                            },
                        );
                        println!(
                            "{}",
                            trade_sim::format_trade_sim_ruleset_grid_validation_report(&validation)
                        );
                    }
                }
            }
        },
        Command::TradeSim {
            config,
            limit,
            max_hold,
            risk_bps,
            payout_r,
            min_samples,
            min_win_rate,
            cache_dir,
            refresh_cache,
        } => {
            let config = load_required_config(&config)?;
            let cache_options = backtest::BacktestCacheOptions {
                cache_dir: cache_dir.clone(),
                refresh: refresh_cache,
            };
            let backtest_report = backtest::run_recent_binance_backtest_with_entry_mode_and_cache(
                &config,
                limit,
                vec![max_hold],
                BacktestEntryMode::StructureEntry,
                Some(cache_options),
            )
            .await?;
            println!("{}", backtest::format_backtest_report(&backtest_report));
            let plan = backtest::planned_recent_backtest_fetches(&config, limit, &[max_hold]);
            let cache = backtest::BacktestSeriesCache::new(&cache_dir);
            let key = backtest::BacktestCacheKey::new(
                "futures",
                &config.futures_pair,
                Some(&config.futures_contract_type),
                "1m",
            );
            let futures_1m = cache
                .load_recent_candles(&key, plan.futures_1m_limit)?
                .ok_or_else(|| anyhow::anyhow!("missing futures 1m backtest cache"))?;
            let trade_sim_config = trade_sim::TradeSimConfig {
                max_hold_minutes: max_hold,
                risk_bps,
                payout_r,
                min_samples,
                min_win_rate,
            };
            let sim = trade_sim::simulate_trades(&backtest_report, &futures_1m, trade_sim_config);
            println!(
                "{}",
                trade_sim::format_trade_sim_report(&sim, trade_sim_config)
            );
        }
        Command::TradeSimGrid {
            config,
            limit,
            risk_bps,
            max_hold,
            payout_r,
            min_samples,
            min_win_rate,
            candidate_jsonl,
            cache_dir,
            refresh_cache,
        } => {
            let config = load_required_config(&config)?;
            let max_horizon = max_hold.iter().copied().max().unwrap_or(5);
            let cache_options = backtest::BacktestCacheOptions {
                cache_dir: cache_dir.clone(),
                refresh: refresh_cache,
            };
            let backtest_report = backtest::run_recent_binance_backtest_with_entry_mode_and_cache(
                &config,
                limit,
                vec![max_horizon],
                BacktestEntryMode::StructureEntry,
                Some(cache_options),
            )
            .await?;
            println!("{}", backtest::format_backtest_report(&backtest_report));
            let plan = backtest::planned_recent_backtest_fetches(&config, limit, &[max_horizon]);
            let cache = backtest::BacktestSeriesCache::new(&cache_dir);
            let key = backtest::BacktestCacheKey::new(
                "futures",
                &config.futures_pair,
                Some(&config.futures_contract_type),
                "1m",
            );
            let futures_1m = cache
                .load_recent_candles(&key, plan.futures_1m_limit)?
                .ok_or_else(|| anyhow::anyhow!("missing futures 1m backtest cache"))?;
            let grid = trade_sim::simulate_trade_grid(
                &backtest_report,
                &futures_1m,
                trade_sim::TradeSimGridConfig {
                    risk_bps_values: risk_bps,
                    max_hold_values: max_hold,
                    payout_r,
                    min_samples,
                    min_win_rate,
                },
            );
            println!("{}", trade_sim::format_trade_sim_grid_report(&grid));
            if let Some(path) = candidate_jsonl {
                let jsonl = trade_sim::format_trade_sim_grid_candidate_jsonl(&grid);
                std::fs::write(&path, jsonl).with_context(|| {
                    format!("failed to write candidate jsonl to {}", path.display())
                })?;
                eprintln!(
                    "[trade-sim-grid] candidate jsonl written to {}",
                    path.display()
                );
            }
        }
        Command::RiskReport {
            source,
            path,
            config,
        } => {
            if source != "paper" {
                anyhow::bail!("risk-report 当前只支持 --source paper");
            }
            let config = load_required_config(&config)?;
            let path = path
                .unwrap_or_else(|| PathBuf::from(&config.alert.alpha_paper_settlement_csv_path));
            let outcomes = risk_report::load_paper_outcomes_from_csv(&path)?;
            println!("{}", risk_report::format_strategy_risk_report(&outcomes));
            println!("{}", risk_report::format_r2s_hq_diagnostic_report(&path)?);
        }
        Command::Governance { command } => match command {
            GovernanceCommand::Evaluate {
                config,
                paper_csv,
                min_samples,
                min_win_rate,
                min_expectancy_r,
                max_losing_streak,
            } => {
                let config = load_required_config(&config)?;
                let paper_csv = paper_csv.unwrap_or_else(|| {
                    PathBuf::from(&config.alert.alpha_paper_settlement_csv_path)
                });
                let outcomes = risk_report::load_paper_outcomes_from_csv(&paper_csv)?;
                let thresholds = GovernanceThresholds {
                    min_samples: min_samples.unwrap_or(config.governance.min_paper_samples),
                    min_win_rate: min_win_rate.unwrap_or(config.governance.min_win_rate),
                    min_expectancy_r: min_expectancy_r
                        .unwrap_or(config.governance.min_expectancy_r),
                    max_losing_streak: max_losing_streak
                        .unwrap_or(config.governance.max_losing_streak),
                    demote_after_failures: config.governance.demote_after_failures,
                };
                let report =
                    governance::format_governance_evaluation(&config.alpha, &outcomes, &thresholds);
                println!("{report}");
            }
        },
        Command::Slo { command } => match command {
            SloCommand::Report { input, feed } => {
                let observations = slo::load_feed_observations_jsonl(&input)?;
                let summary = slo::summarize_feed_slo(feed, &observations);
                println!("{}", serde_json::to_string_pretty(&summary)?);
            }
        },
        Command::Replay { command } => match command {
            ReplayCommand::Verify {
                input,
                decision_receive_time_ms,
            } => {
                let mut events = replay::load_replay_events_jsonl(&input)?;
                replay::sort_replay_events(&mut events);
                replay::verify_no_future_inputs(decision_receive_time_ms, &events)?;
                println!(
                    "replay verify ok | events={} | decision_receive_time_ms={}",
                    events.len(),
                    decision_receive_time_ms
                );
            }
        },
        Command::OpsReport {
            config,
            paper_csv,
            slo_dir,
        } => {
            let config = load_required_config(&config)?;
            let paper_csv = paper_csv
                .unwrap_or_else(|| PathBuf::from(&config.alert.alpha_paper_settlement_csv_path));
            let slo_dir = slo_dir.unwrap_or_else(|| PathBuf::from(&config.slo.artifacts_dir));
            let outcomes = risk_report::load_paper_outcomes_from_csv(&paper_csv)?;
            let slo_summaries = ops_report::load_slo_summaries_from_dir(&slo_dir)?;
            let thresholds = GovernanceThresholds {
                min_samples: config.governance.min_paper_samples,
                min_win_rate: config.governance.min_win_rate,
                min_expectancy_r: config.governance.min_expectancy_r,
                max_losing_streak: config.governance.max_losing_streak,
                demote_after_failures: config.governance.demote_after_failures,
            };
            let report = ops_report::build_ops_report(ops_report::OpsReportInput {
                outcomes,
                slo_summaries,
                thresholds,
            });
            println!("{}", ops_report::format_ops_report(&report));
        }
        Command::DailyReport {
            config,
            paper_csv,
            slo_dir,
            pending_json,
            output,
        } => {
            let config = load_required_config(&config)?;
            let paper_csv = paper_csv
                .unwrap_or_else(|| PathBuf::from(&config.alert.alpha_paper_settlement_csv_path));
            let slo_dir = slo_dir.unwrap_or_else(|| PathBuf::from(&config.slo.artifacts_dir));
            let pending_json = pending_json.unwrap_or_else(|| {
                PathBuf::from(format!(
                    "{}.pending.json",
                    config.alert.alpha_paper_settlement_csv_path
                ))
            });
            let now = chrono::Utc::now();
            let output = output.unwrap_or_else(|| {
                daily_report::default_daily_report_output_path(
                    &PathBuf::from(&config.daily_report.artifacts_dir),
                    now,
                )
            });
            let outcomes = risk_report::load_paper_outcomes_from_csv(&paper_csv)?;
            let slo_summaries = ops_report::load_slo_summaries_from_dir(&slo_dir)?;
            let pending_summary = daily_report::PendingSettlementSummary::from_pending_file(
                &pending_json,
                now,
                config.daily_report.pending_overdue_minutes,
            )?;
            let thresholds = GovernanceThresholds {
                min_samples: config.governance.min_paper_samples,
                min_win_rate: config.governance.min_win_rate,
                min_expectancy_r: config.governance.min_expectancy_r,
                max_losing_streak: config.governance.max_losing_streak,
                demote_after_failures: config.governance.demote_after_failures,
            };
            let report = daily_report::build_daily_report(daily_report::DailyReportInput {
                generated_at: now,
                outcomes,
                slo_summaries,
                thresholds,
                pending_summary,
                slo_latency_warn_ms: config.slo.latency_warn_ms,
                slo_availability_warn: config.slo.availability_warn,
            });
            daily_report::write_daily_report_json(&report, &output)?;
            println!("{}", daily_report::format_daily_report(&report));
            println!("日报已写入 {}", output.display());
        }
        Command::MicrostructureEdge {
            config,
            path,
            horizon_sec,
            research_action,
            payout_r,
            min_samples,
            cluster_gap_sec,
            top,
            recent_hours,
            window_hours,
            train_fraction,
            schedule_seed,
            slot_start_ms,
            random_offset_minutes,
            window_start_ms,
            window_end_ms,
            settlement_delay_sec,
            finalized_at_ms,
            include_low_quality,
            output_json,
        } => {
            let config = load_required_config(&config)?;
            let path = path
                .unwrap_or_else(|| PathBuf::from(&config.alert.microstructure_markouts_csv_path));
            let (mut records, window_coverage) = match (window_start_ms, window_end_ms) {
                (Some(start_ms), Some(end_ms)) => {
                    let loaded = microstructure_edge::load_microstructure_markout_window(
                        &path, start_ms, end_ms,
                    )?;
                    (loaded.records, Some(loaded.coverage))
                }
                _ => (
                    microstructure_edge::load_microstructure_markouts_csv(&path)?,
                    None,
                ),
            };
            if let Some(recent_hours) = recent_hours {
                records = microstructure_edge::filter_recent_records(&records, recent_hours);
            }
            if let Some(research_action) = research_action {
                records.retain(|record| record.research_action == research_action);
            }
            let edge_config = microstructure_edge::EdgeBaselineConfig {
                horizon_sec,
                payout_r,
                min_samples,
                cluster_gap_sec,
                high_confidence_only: !include_low_quality,
                execution_grade_only: !include_low_quality,
                max_markout_lag_ms: config.microstructure_samples.max_markout_lag_ms,
            };
            let forward_values = (
                schedule_seed,
                slot_start_ms,
                random_offset_minutes,
                window_start_ms,
                window_end_ms,
                finalized_at_ms,
            );
            let forward_spec = match forward_values {
                (
                    Some(schedule_seed),
                    Some(slot_start_ms),
                    Some(random_offset_minutes),
                    Some(window_start_ms),
                    Some(window_end_ms),
                    Some(finalized_at_ms),
                ) => {
                    anyhow::ensure!(
                        recent_hours.is_none() && window_hours.is_none(),
                        "forward window options cannot be combined with historical window options"
                    );
                    Some(microstructure_edge::ForwardWindowSpec {
                        schedule_seed,
                        slot_start_ms,
                        random_offset_minutes,
                        window_start_ms,
                        window_end_ms,
                        settlement_delay_sec,
                        finalized_at_ms,
                    })
                }
                (None, None, None, None, None, None) => None,
                _ => anyhow::bail!(
                    "forward window requires schedule-seed, slot-start-ms, random-offset-minutes, window-start-ms, window-end-ms, and finalized-at-ms"
                ),
            };
            anyhow::ensure!(
                train_fraction.is_none() || (forward_spec.is_none() && window_hours.is_none()),
                "train-fraction cannot be combined with forward or fixed-window options"
            );
            let output_payload = if let Some(train_fraction) = train_fraction {
                let report = microstructure_edge::build_out_of_sample_edge_report(
                    &records,
                    edge_config,
                    train_fraction,
                )?;
                println!(
                    "时间顺序样本外验证 | train={:.1}% | train_groups={} | train_eval={} | oos_eval={}",
                    train_fraction * 100.0,
                    report.selected_train_groups,
                    report.train.evaluated_rows,
                    report.evaluation.evaluated_rows
                );
                println!(
                    "训练段:\n{}验证段:\n{}",
                    microstructure_edge::format_edge_baseline_report(&report.train, top),
                    microstructure_edge::format_edge_baseline_report(&report.evaluation, top)
                );
                serde_json::to_string_pretty(&report)?
            } else if let Some(spec) = forward_spec {
                let mut report = microstructure_edge::build_forward_window_edge_report(
                    &records,
                    edge_config,
                    spec,
                )?;
                report.coverage = window_coverage;
                println!(
                    "实时随机窗口 | slot={} | offset={}m | window={} -> {} | settle={}s",
                    report.schedule.slot_start,
                    report.schedule.random_offset_minutes,
                    report.schedule.window_start,
                    report.schedule.window_end,
                    report.schedule.settlement_delay_sec
                );
                println!(
                    "{}",
                    microstructure_edge::format_edge_baseline_report(&report.report, top)
                );
                serde_json::to_string_pretty(&report)?
            } else if let Some(window_hours) = window_hours {
                let reports = microstructure_edge::build_windowed_edge_baseline_reports(
                    &records,
                    edge_config,
                    window_hours,
                );
                println!(
                    "{}",
                    microstructure_edge::format_windowed_edge_baseline_reports(&reports, top)
                );
                serde_json::to_string_pretty(&reports)?
            } else {
                let report = microstructure_edge::build_edge_baseline_report(&records, edge_config);
                println!(
                    "{}",
                    microstructure_edge::format_edge_baseline_report(&report, top)
                );
                serde_json::to_string_pretty(&report)?
            };
            let output_json = output_json.unwrap_or_else(|| {
                let template = if window_start_ms.is_some() {
                    &config.research_outputs.forward_edge_report_template
                } else {
                    &config.research_outputs.microstructure_edge_report_template
                };
                render_research_output_path(template, window_start_ms, window_end_ms)
            });
            if let Some(parent) = output_json.parent() {
                if !parent.as_os_str().is_empty() {
                    std::fs::create_dir_all(parent).with_context(|| {
                        format!("failed to create output dir {}", parent.display())
                    })?;
                }
            }
            std::fs::write(&output_json, output_payload)
                .with_context(|| format!("failed to write {}", output_json.display()))?;
            eprintln!("edge 报表 JSON 已写入 {}", output_json.display());
        }
        Command::MicrostructureFreezeUpdate {
            config,
            path,
            window_id,
            window_start_ms,
            window_end_ms,
            settlement_delay_sec,
            finalized_at_ms,
            cluster_gap_sec,
            include_low_quality,
            state_path,
            output_json,
        } => {
            let config = load_required_config(&config)?;
            anyhow::ensure!(
                config.microstructure_freeze.enabled,
                "microstructure freeze pipeline is disabled"
            );
            anyhow::ensure!(
                !config.microstructure_freeze.auto_register_paper
                    && !config.microstructure_freeze.auto_register_live,
                "automatic Paper or Live registration is forbidden"
            );
            anyhow::ensure!(
                window_end_ms > window_start_ms,
                "freeze window end must be after start"
            );
            let settlement_delay_ms = i64::try_from(settlement_delay_sec)
                .context("settlement delay exceeds i64")?
                .saturating_mul(1_000);
            anyhow::ensure!(
                finalized_at_ms >= window_end_ms.saturating_add(settlement_delay_ms),
                "freeze window cannot finalize before all 600s markouts are due"
            );

            let path = path
                .unwrap_or_else(|| PathBuf::from(&config.alert.microstructure_markouts_csv_path));
            let loaded = microstructure_edge::load_microstructure_markout_window(
                &path,
                window_start_ms,
                window_end_ms,
            )?;
            loaded.ensure_complete()?;
            let edge_config = microstructure_edge::EdgeBaselineConfig {
                horizon_sec: 600,
                payout_r: 0.8,
                min_samples: 1,
                cluster_gap_sec,
                high_confidence_only: !include_low_quality,
                execution_grade_only: !include_low_quality,
                max_markout_lag_ms: config.microstructure_samples.max_markout_lag_ms,
            };
            let metrics = microstructure_edge::build_freeze_window_metrics(
                &loaded.records,
                edge_config,
                window_start_ms,
                window_end_ms,
            );
            let window = microstructure_freeze::FreezeWindowUpdate {
                window_id,
                window_start_ms,
                window_end_ms,
                finalized_at_ms,
                metrics,
            };
            let state_path = state_path
                .unwrap_or_else(|| PathBuf::from(&config.microstructure_freeze.state_path));
            let _state_lock = microstructure_freeze::acquire_freeze_state_lock(&state_path)?;
            let mut state = microstructure_freeze::load_freeze_state(&state_path)?;
            let update = microstructure_freeze::apply_freeze_window(
                &mut state,
                &config.microstructure_freeze,
                &window,
            )?;
            microstructure_freeze::persist_freeze_state_atomic(&state_path, &state)?;

            let output_json = output_json.unwrap_or_else(|| {
                render_research_output_path(
                    &config.microstructure_freeze.report_template,
                    Some(window_start_ms),
                    Some(window_end_ms),
                )
            });
            let report = microstructure_freeze::FrozenValidationReport {
                schema_version: microstructure_freeze::FREEZE_STATE_SCHEMA_VERSION.to_string(),
                generated_at_ms: finalized_at_ms,
                window,
                update: update.clone(),
                state: microstructure_freeze::FrozenValidationStateSummary::from_state(&state),
            };
            microstructure_freeze::persist_frozen_validation_report_atomic(&output_json, &report)?;
            println!(
                "[冻结] window={} | duplicate={} | new={} | candidates={} | state={} | report={}",
                update.window_id,
                update.duplicate_window,
                update.newly_frozen.len(),
                update.candidate_count,
                state_path.display(),
                output_json.display()
            );
        }
        Command::ThreeStateBacktest {
            config: config_path,
            state_path,
            markout_path,
            include_legacy,
            horizon_sec,
            payout_r,
            train_fraction,
            output_json,
        } => {
            let runtime_config = load_required_config(&config_path)?;
            let state_paths =
                three_state_backtest::discover_history_paths(&state_path, include_legacy);
            let markout_paths =
                three_state_backtest::discover_history_paths(&markout_path, include_legacy);
            let backtest_config = three_state_backtest::ThreeStateBacktestConfig {
                horizon_sec,
                payout_r,
                train_fraction,
            };
            let report = three_state_backtest::build_three_state_backtest_from_paths(
                &state_paths,
                &markout_paths,
                backtest_config,
            )?;
            println!(
                "历史文件 | state={} | markout={}",
                state_paths
                    .iter()
                    .map(|path| path.display().to_string())
                    .collect::<Vec<_>>()
                    .join(", "),
                markout_paths
                    .iter()
                    .map(|path| path.display().to_string())
                    .collect::<Vec<_>>()
                    .join(", ")
            );
            println!(
                "{}",
                three_state_backtest::format_three_state_backtest_report(&report)
            );
            let output_json = output_json.unwrap_or_else(|| {
                render_research_output_path(
                    &runtime_config
                        .research_outputs
                        .three_state_backtest_report_template,
                    None,
                    None,
                )
            });
            let output_json = three_state_backtest::write_compressed_json(&report, &output_json)?;
            println!("三态历史回放 JSON.GZ 已写入 {}", output_json.display());
        }
        Command::AlphaContextEdge {
            config,
            path,
            horizon_sec,
            payout_r,
            cluster_gap_sec,
            min_samples,
            top,
            recent_hours,
            selected_only,
            execution_allowed_only,
            output_json,
        } => {
            let config = load_required_config(&config)?;
            let path = path
                .unwrap_or_else(|| PathBuf::from(&config.alert.alpha_context_markouts_csv_path));
            let mut records = alpha_context::load_alpha_context_markouts_csv(&path)?;
            if let Some(recent_hours) = recent_hours {
                records =
                    alpha_context::filter_recent_alpha_context_records(&records, recent_hours);
            }
            let report = alpha_context::build_alpha_context_edge_report(
                &records,
                alpha_context::AlphaContextEdgeConfig {
                    horizon_sec,
                    payout_r,
                    min_samples,
                    selected_only,
                    execution_allowed_only,
                    cluster_gap_sec,
                    max_markout_lag_ms: config.microstructure_samples.max_markout_lag_ms,
                },
            );
            println!(
                "{}",
                alpha_context::format_alpha_context_edge_report(&report, top)
            );
            let output_json = output_json.unwrap_or_else(|| {
                render_research_output_path(
                    &config.research_outputs.alpha_context_edge_report_template,
                    None,
                    None,
                )
            });
            if let Some(parent) = output_json.parent() {
                if !parent.as_os_str().is_empty() {
                    std::fs::create_dir_all(parent).with_context(|| {
                        format!("failed to create output dir {}", parent.display())
                    })?;
                }
            }
            std::fs::write(&output_json, serde_json::to_vec_pretty(&report)?)
                .with_context(|| format!("failed to write {}", output_json.display()))?;
            eprintln!("Alpha上下文 Edge JSON 已写入 {}", output_json.display());
        }
    }
    Ok(())
}

pub(super) fn validate_liquidity_output_mode(
    watch: bool,
    output: LiquidityOutputMode,
) -> anyhow::Result<()> {
    if watch && output == LiquidityOutputMode::Json {
        anyhow::bail!("`liquidity --watch` 不能搭配 `--output json`，请使用 `--output json-stream`")
    }
    if !watch && output == LiquidityOutputMode::JsonStream {
        anyhow::bail!("`--output json-stream` 只能与 `--watch` 一起使用")
    }
    if !watch && output == LiquidityOutputMode::LatencyJsonStream {
        anyhow::bail!("`--output latency-json-stream` 只能与 `--watch` 一起使用")
    }
    Ok(())
}

fn render_research_output_path(
    template: &str,
    window_start_ms: Option<i64>,
    window_end_ms: Option<i64>,
) -> PathBuf {
    let timestamp = chrono::Utc::now().format("%Y%m%dT%H%M%SZ").to_string();
    let window_start = window_start_ms
        .map(|value| (value / 1_000).to_string())
        .unwrap_or_else(|| "window_start".to_string());
    let window_end = window_end_ms
        .map(|value| (value / 1_000).to_string())
        .unwrap_or_else(|| "window_end".to_string());
    PathBuf::from(
        template
            .replace("{timestamp}", &timestamp)
            .replace("{window_start}", &window_start)
            .replace("{window_end}", &window_end),
    )
}
