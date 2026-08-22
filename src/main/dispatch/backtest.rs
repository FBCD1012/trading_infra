use super::*;
use trading_runtime::backtest::{self, BacktestEntryMode};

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
        _ => unreachable!("non-Backtest command routed to Backtest adapter"),
    }
    Ok(())
}
