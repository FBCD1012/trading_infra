use super::*;
use trading_infra::settlement::{SqliteSettlementStore, load_health};

pub(super) async fn dispatch(command: Command) -> anyhow::Result<()> {
    match command {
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
            min_samples,
            min_win_rate,
        } => {
            let config = load_required_config(&config)?;
            let backtest_report = backtest::run_recent_binance_backtest_with_entry_mode(
                &config,
                limit,
                vec![SETTLEMENT_HORIZON_MINUTES],
                BacktestEntryMode::ScanClose,
            )
            .await?;
            println!("{}", backtest::format_backtest_report(&backtest_report));
            let optimization_config = optimization::OptimizationConfig {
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
                limit,
                min_samples,
                min_win_rate,
                cache_dir,
                refresh_cache,
            } => {
                let config = load_required_config(&config)?;
                let backtest_report =
                    backtest::run_recent_binance_backtest_with_entry_mode_and_cache(
                        &config,
                        limit,
                        vec![SETTLEMENT_HORIZON_MINUTES],
                        BacktestEntryMode::ScanClose,
                        Some(backtest::BacktestCacheOptions {
                            cache_dir: cache_dir.clone(),
                            refresh: refresh_cache,
                        }),
                    )
                    .await?;
                println!("{}", backtest::format_backtest_report(&backtest_report));
                let ruleset_config = ruleset::RulesetConfig {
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
        },

        Command::RiskReport {
            source,
            path,
            output,
            config,
        } => {
            if source != "paper" {
                anyhow::bail!("risk-report 当前只支持 --source paper");
            }
            let config = load_required_config(&config)?;
            let path = path
                .unwrap_or_else(|| PathBuf::from(&config.alert.alpha_paper_settlement_csv_path));
            let outcomes = risk_report::load_paper_outcomes_from_csv(&path)?;
            let report = risk_report::format_strategy_risk_report(&outcomes);
            println!("{report}");
            println!("{}", risk_report::format_r2s_hq_diagnostic_report(&path)?);
            let output = output.unwrap_or_else(|| {
                risk_report::default_risk_report_output_path(
                    &PathBuf::from(&config.risk_reporting.artifacts_dir),
                    chrono::Utc::now(),
                )
            });
            risk_report::write_strategy_risk_report(&outcomes, &output)?;
            println!("风险报告已写入 {}", output.display());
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
                let report = format_governance_evaluation(&config.alpha, &outcomes, &thresholds);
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
            let now = chrono::Utc::now();
            let output = output.unwrap_or_else(|| {
                daily_report::default_daily_report_output_path(
                    &PathBuf::from(&config.daily_report.artifacts_dir),
                    now,
                )
            });
            let outcomes = risk_report::load_paper_outcomes_from_csv(&paper_csv)?;
            let slo_summaries = ops_report::load_slo_summaries_from_dir(&slo_dir)?;
            let pending_summary = pending_json
                .map(|path| {
                    daily_report::PendingSettlementSummary::from_pending_file(
                        &path,
                        now,
                        config.daily_report.pending_overdue_minutes,
                    )
                })
                .transpose()?
                .unwrap_or_else(daily_report::PendingSettlementSummary::kernel_owned);
            let settlement_store = SqliteSettlementStore::open(
                &config.settlement.database_path,
                config.settlement.busy_timeout_ms,
            )?;
            let settlement_health = load_health(&settlement_store, now.timestamp_millis())?;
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
                settlement_health,
                slo_latency_warn_ms: config.slo.latency_warn_ms,
                slo_availability_warn: config.slo.availability_warn,
            });
            daily_report::write_daily_report_json(&report, &output)?;
            println!("{}", daily_report::format_daily_report(&report));
            println!("日报已写入 {}", output.display());
        }

        _ => unreachable!("non-governance command routed to governance dispatcher"),
    }
    Ok(())
}

fn format_governance_evaluation(
    alpha_config: &trading_runtime::config::AlphaConfig,
    outcomes: &[risk_report::StrategyOutcome],
    thresholds: &GovernanceThresholds,
) -> String {
    use trading_core::governance::{AlphaGovernanceState, AlphaStage, assess_rule_governance};

    let mut by_rule = BTreeMap::<String, Vec<risk_report::StrategyOutcome>>::new();
    for outcome in outcomes {
        by_rule
            .entry(outcome.rule_id.clone())
            .or_default()
            .push(outcome.clone());
    }

    let mut labels = alpha_config.active_rule_labels();
    labels.extend(alpha_config.research_rule_labels());
    for label in by_rule.keys() {
        if !labels.iter().any(|existing| existing == label) {
            labels.push(label.clone());
        }
    }
    labels.dedup();

    let mut output = String::from("Alpha治理评估\n");
    if labels.is_empty() {
        output.push_str("  无 Alpha 规则或纸面样本\n");
        return output;
    }

    for label in labels {
        let stage = alpha_config
            .stage_for_label(&label)
            .map(|stage| match stage {
                trading_runtime::config::AlphaRuleStage::Live => AlphaStage::Live,
                trading_runtime::config::AlphaRuleStage::Paper => AlphaStage::Paper,
                trading_runtime::config::AlphaRuleStage::Research => AlphaStage::Research,
            })
            .unwrap_or(AlphaStage::Research);
        let rule_outcomes = by_rule.remove(&label).unwrap_or_default();
        let metrics = risk_report::calculate_strategy_risk_metrics(&label, &rule_outcomes);
        let assessment = assess_rule_governance(
            &AlphaGovernanceState {
                rule_id: label.clone(),
                stage,
                consecutive_failures: 0,
            },
            &metrics,
            thresholds,
        );
        output.push_str(&format!(
            "  {} | stage={:?} n={} win={:.1}% exp={:+.3}R streak={} => {:?}",
            label,
            stage,
            metrics.samples,
            metrics.win_rate * 100.0,
            metrics.expectancy_r,
            metrics.max_losing_streak,
            assessment.decision
        ));
        if !assessment.reasons.is_empty() {
            output.push_str(&format!(" | {}", assessment.reasons.join("; ")));
        }
        output.push('\n');
    }
    output
}
