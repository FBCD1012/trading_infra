use anyhow::Context;
use clap::{Parser, Subcommand, ValueEnum};
use std::{net::SocketAddr, path::PathBuf};
use tracing_subscriber::{EnvFilter, fmt::format::FmtSpan};
use trading_system::{
    app,
    backtest::{self, BacktestEntryMode},
    config::Config,
    daily_report,
    governance::{self, GovernanceThresholds},
    liquidity::runtime,
    ops_report, optimization, replay,
    research::{alpha_context, microstructure_edge, three_state_backtest},
    risk_report, ruleset, slo,
    strategy::liquidity_link::StrategyLiquidityLink,
    trade_sim,
};

#[derive(Debug, Parser)]
#[command(name = "trading_system")]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Debug, Subcommand)]
enum Command {
    Run {
        #[arg(long, default_value = "config.yaml")]
        config: String,
        #[arg(long)]
        dry_run: bool,
        #[arg(long, alias = "liquidity-url")]
        liquidity_snapshot_url: Option<String>,
        #[arg(long)]
        quiet_startup: bool,
    },
    Liquidity {
        #[arg(long, default_value = "config.yaml")]
        config: String,
        #[arg(long)]
        watch: bool,
        #[arg(long, value_enum, default_value_t = LiquidityOutputMode::Text)]
        output: LiquidityOutputMode,
        #[arg(long)]
        interval_secs: Option<u64>,
        #[arg(long, default_value_t = 500)]
        interval_ms: u64,
    },
    LiquidityServe {
        #[arg(long, default_value = "config.yaml")]
        config: String,
        #[arg(long, default_value = "127.0.0.1:8787")]
        bind: SocketAddr,
        #[arg(long, default_value_t = 500)]
        interval_ms: u64,
    },
    Backtest {
        #[arg(long, default_value = "config.yaml")]
        config: String,
        #[arg(long, default_value_t = 1000)]
        limit: usize,
        #[arg(long, value_delimiter = ',', default_value = "1,3,5,10")]
        horizons: Vec<usize>,
        #[arg(long, value_enum, default_value_t = EntryModeArg::ScanClose)]
        entry_mode: EntryModeArg,
    },
    Optimize {
        #[arg(long, default_value = "config.yaml")]
        config: String,
        #[arg(long, default_value_t = 1000)]
        limit: usize,
        #[arg(long, default_value_t = 10)]
        horizon: usize,
        #[arg(long, default_value_t = 0.8)]
        payout_odds: f64,
        #[arg(long, default_value_t = 10)]
        min_samples: usize,
        #[arg(long, default_value_t = 0.56)]
        min_win_rate: f64,
        #[arg(long, value_enum, default_value_t = EntryModeArg::ScanClose)]
        entry_mode: EntryModeArg,
    },
    Ruleset {
        #[command(subcommand)]
        command: RulesetCommand,
    },
    TradeSim {
        #[arg(long, default_value = "config.yaml")]
        config: String,
        #[arg(long, default_value_t = 1000)]
        limit: usize,
        #[arg(long, default_value_t = 5)]
        max_hold: usize,
        #[arg(long, default_value_t = 10.0)]
        risk_bps: f64,
        #[arg(long, default_value_t = 0.8)]
        payout_r: f64,
        #[arg(long, default_value_t = 50)]
        min_samples: usize,
        #[arg(long, default_value_t = 0.65)]
        min_win_rate: f64,
        #[arg(long, default_value = ".cache/backtest")]
        cache_dir: PathBuf,
        #[arg(long)]
        refresh_cache: bool,
    },
    TradeSimGrid {
        #[arg(long, default_value = "config.yaml")]
        config: String,
        #[arg(long, default_value_t = 1000)]
        limit: usize,
        #[arg(long, value_delimiter = ',', default_value = "4,6,8,10,12,15")]
        risk_bps: Vec<f64>,
        #[arg(long, value_delimiter = ',', default_value = "3,5,8,10")]
        max_hold: Vec<usize>,
        #[arg(long, default_value_t = 0.8)]
        payout_r: f64,
        #[arg(long, default_value_t = 50)]
        min_samples: usize,
        #[arg(long, default_value_t = 0.65)]
        min_win_rate: f64,
        #[arg(long)]
        candidate_jsonl: Option<PathBuf>,
        #[arg(long, default_value = ".cache/backtest")]
        cache_dir: PathBuf,
        #[arg(long)]
        refresh_cache: bool,
    },
    RiskReport {
        #[arg(long, default_value = "paper")]
        source: String,
        #[arg(long)]
        path: Option<PathBuf>,
        #[arg(long, default_value = "config.yaml")]
        config: String,
    },
    Governance {
        #[command(subcommand)]
        command: GovernanceCommand,
    },
    Slo {
        #[command(subcommand)]
        command: SloCommand,
    },
    Replay {
        #[command(subcommand)]
        command: ReplayCommand,
    },
    OpsReport {
        #[arg(long, default_value = "config.yaml")]
        config: String,
        #[arg(long)]
        paper_csv: Option<PathBuf>,
        #[arg(long)]
        slo_dir: Option<PathBuf>,
    },
    DailyReport {
        #[arg(long, default_value = "config.yaml")]
        config: String,
        #[arg(long)]
        paper_csv: Option<PathBuf>,
        #[arg(long)]
        slo_dir: Option<PathBuf>,
        #[arg(long)]
        pending_json: Option<PathBuf>,
        #[arg(long)]
        output: Option<PathBuf>,
    },
    MicrostructureEdge {
        #[arg(long, default_value = "config.yaml")]
        config: String,
        #[arg(long)]
        path: Option<PathBuf>,
        #[arg(long, default_value_t = 600)]
        horizon_sec: u64,
        #[arg(long)]
        research_action: Option<String>,
        #[arg(long, default_value_t = 0.8)]
        payout_r: f64,
        #[arg(long, default_value_t = 50)]
        min_samples: usize,
        #[arg(long, default_value_t = 15)]
        cluster_gap_sec: u64,
        #[arg(long, default_value_t = 20)]
        top: usize,
        #[arg(long)]
        recent_hours: Option<u64>,
        #[arg(long)]
        window_hours: Option<u64>,
        #[arg(long)]
        train_fraction: Option<f64>,
        #[arg(long)]
        schedule_seed: Option<u64>,
        #[arg(long)]
        slot_start_ms: Option<i64>,
        #[arg(long)]
        random_offset_minutes: Option<u64>,
        #[arg(long)]
        window_start_ms: Option<i64>,
        #[arg(long)]
        window_end_ms: Option<i64>,
        #[arg(long, default_value_t = 600)]
        settlement_delay_sec: u64,
        #[arg(long)]
        finalized_at_ms: Option<i64>,
        #[arg(long)]
        include_low_quality: bool,
        #[arg(long)]
        output_json: Option<PathBuf>,
    },
    ThreeStateBacktest {
        #[arg(long, default_value = "config.yaml")]
        config: String,
        #[arg(long, default_value = "logs/microstructure_state_samples_v3.csv")]
        state_path: PathBuf,
        #[arg(long, default_value = "logs/microstructure_markouts_v3.csv")]
        markout_path: PathBuf,
        #[arg(long)]
        include_legacy: bool,
        #[arg(long, default_value_t = 600)]
        horizon_sec: u64,
        #[arg(long, default_value_t = 0.8)]
        payout_r: f64,
        #[arg(long, default_value_t = 0.7)]
        train_fraction: f64,
        #[arg(long)]
        output_json: Option<PathBuf>,
    },
    AlphaContextEdge {
        #[arg(long, default_value = "config.yaml")]
        config: String,
        #[arg(long)]
        path: Option<PathBuf>,
        #[arg(long, default_value_t = 600)]
        horizon_sec: u64,
        #[arg(long, default_value_t = 0.8)]
        payout_r: f64,
        #[arg(long, default_value_t = 5)]
        cluster_gap_sec: u64,
        #[arg(long, default_value_t = 10)]
        min_samples: usize,
        #[arg(long, default_value_t = 30)]
        top: usize,
        #[arg(long)]
        recent_hours: Option<u64>,
        #[arg(long)]
        selected_only: bool,
        #[arg(long)]
        execution_allowed_only: bool,
        #[arg(long)]
        output_json: Option<PathBuf>,
    },
}

#[derive(Debug, Subcommand)]
enum GovernanceCommand {
    Evaluate {
        #[arg(long, default_value = "config.yaml")]
        config: String,
        #[arg(long)]
        paper_csv: Option<PathBuf>,
        #[arg(long)]
        min_samples: Option<usize>,
        #[arg(long)]
        min_win_rate: Option<f64>,
        #[arg(long)]
        min_expectancy_r: Option<f64>,
        #[arg(long)]
        max_losing_streak: Option<usize>,
    },
}

#[derive(Debug, Subcommand)]
enum SloCommand {
    Report {
        #[arg(long)]
        input: PathBuf,
        #[arg(long)]
        feed: String,
    },
}

#[derive(Debug, Subcommand)]
enum ReplayCommand {
    Verify {
        #[arg(long)]
        input: PathBuf,
        #[arg(long)]
        decision_receive_time_ms: i64,
    },
}

#[derive(Debug, Subcommand)]
enum RulesetCommand {
    Validate {
        #[arg(long, default_value = "config.yaml")]
        config: String,
        #[arg(long, value_enum, default_value_t = RulesetValidationMode::Direction)]
        mode: RulesetValidationMode,
        #[arg(long, default_value_t = 1000)]
        limit: usize,
        #[arg(long, value_delimiter = ',', default_value = "5,8,10")]
        horizons: Vec<usize>,
        #[arg(long, default_value_t = 0.8)]
        payout_odds: f64,
        #[arg(long, value_delimiter = ',', default_value = "30")]
        max_hold: Vec<usize>,
        #[arg(long, value_delimiter = ',', default_value = "13")]
        risk_bps: Vec<f64>,
        #[arg(long, default_value_t = 0.8)]
        payout_r: f64,
        #[arg(long)]
        split_halves: bool,
        #[arg(long, default_value_t = 50)]
        min_samples: usize,
        #[arg(long, default_value_t = 0.65)]
        min_win_rate: f64,
        #[arg(long, default_value = ".cache/backtest")]
        cache_dir: PathBuf,
        #[arg(long)]
        refresh_cache: bool,
    },
}

#[derive(Debug, Clone, Copy, ValueEnum, PartialEq, Eq)]
enum RulesetValidationMode {
    Direction,
    TradeSim,
    TradeSimGrid,
}

#[derive(Debug, Clone, Copy, ValueEnum, PartialEq, Eq)]
enum LiquidityOutputMode {
    Text,
    Json,
    JsonStream,
    LatencyJsonStream,
}

#[derive(Debug, Clone, Copy, ValueEnum, PartialEq, Eq)]
enum EntryModeArg {
    ScanClose,
    StructureEntry,
}

impl From<EntryModeArg> for BacktestEntryMode {
    fn from(value: EntryModeArg) -> Self {
        match value {
            EntryModeArg::ScanClose => BacktestEntryMode::ScanClose,
            EntryModeArg::StructureEntry => BacktestEntryMode::StructureEntry,
        }
    }
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info")),
        )
        .with_span_events(FmtSpan::CLOSE)
        .init();

    let cli = Cli::parse();
    match cli.command {
        Command::Run {
            config,
            dry_run,
            liquidity_snapshot_url,
            quiet_startup,
        } => {
            let mut config = Config::load(&config).unwrap_or_default();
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
            let config = Config::load(&config).unwrap_or_default();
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
            let config = Config::load(&config).unwrap_or_default();
            runtime::serve_liquidity(config, bind, interval_ms).await?;
        }
        Command::Backtest {
            config,
            limit,
            horizons,
            entry_mode,
        } => {
            let config = Config::load(&config).unwrap_or_default();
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
            let config = Config::load(&config).unwrap_or_default();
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
                let config = Config::load(&config).unwrap_or_default();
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
            let config = Config::load(&config).unwrap_or_default();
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
            let config = Config::load(&config).unwrap_or_default();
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
            let config = Config::load(&config).unwrap_or_default();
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
                let config = Config::load(&config).unwrap_or_default();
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
            let config = Config::load(&config).unwrap_or_default();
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
            let config = Config::load(&config).unwrap_or_default();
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
            let config = Config::load(&config).unwrap_or_default();
            let path = path
                .unwrap_or_else(|| PathBuf::from(&config.alert.microstructure_markouts_csv_path));
            let mut records = microstructure_edge::load_microstructure_markouts_csv(&path)?;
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
                let report = microstructure_edge::build_forward_window_edge_report(
                    &records,
                    edge_config,
                    spec,
                )?;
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
            let runtime_config = Config::load(&config_path).unwrap_or_default();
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
            let config = Config::load(&config).unwrap_or_default();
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

fn validate_liquidity_output_mode(watch: bool, output: LiquidityOutputMode) -> anyhow::Result<()> {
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

#[cfg(test)]
mod tests {
    use clap::Parser;
    use std::path::PathBuf;

    use super::{
        Cli, Command, EntryModeArg, GovernanceCommand, LiquidityOutputMode, ReplayCommand,
        RulesetCommand, RulesetValidationMode, SloCommand, validate_liquidity_output_mode,
    };

    #[test]
    fn rejects_watch_with_plain_json_output() {
        let err = validate_liquidity_output_mode(true, LiquidityOutputMode::Json)
            .expect_err("watch+json should be rejected");
        assert!(err.to_string().contains("json-stream"));
    }

    #[test]
    fn rejects_non_watch_json_stream() {
        let err = validate_liquidity_output_mode(false, LiquidityOutputMode::JsonStream)
            .expect_err("json-stream without watch should be rejected");
        assert!(err.to_string().contains("--watch"));
    }

    #[test]
    fn run_accepts_quiet_startup_flag() {
        let cli = Cli::try_parse_from(["trading_system", "run", "--quiet-startup"])
            .expect("run should accept --quiet-startup");

        assert!(matches!(cli.command, Command::Run { .. }));
    }

    #[test]
    fn backtest_accepts_comma_delimited_horizons() {
        let cli = Cli::try_parse_from([
            "trading_system",
            "backtest",
            "--limit",
            "500",
            "--horizons",
            "1,5,10",
        ])
        .expect("backtest should accept horizons");

        assert!(matches!(
            cli.command,
            Command::Backtest {
                limit: 500,
                horizons,
                ..
            } if horizons == vec![1, 5, 10]
        ));
    }

    #[test]
    fn backtest_accepts_structure_entry_mode() {
        let cli = Cli::try_parse_from([
            "trading_system",
            "backtest",
            "--entry-mode",
            "structure-entry",
        ])
        .expect("backtest should accept structure entry mode");

        assert!(matches!(
            cli.command,
            Command::Backtest {
                entry_mode: EntryModeArg::StructureEntry,
                ..
            }
        ));
    }

    #[test]
    fn optimize_accepts_payout_and_quality_thresholds() {
        let cli = Cli::try_parse_from([
            "trading_system",
            "optimize",
            "--limit",
            "500",
            "--horizon",
            "10",
            "--payout-odds",
            "0.8",
            "--min-samples",
            "12",
            "--min-win-rate",
            "0.58",
        ])
        .expect("optimize should accept tuning thresholds");

        assert!(matches!(
            cli.command,
            Command::Optimize {
                limit: 500,
                horizon: 10,
                payout_odds,
                min_samples: 12,
                min_win_rate,
                entry_mode: EntryModeArg::ScanClose,
                ..
            } if payout_odds == 0.8 && min_win_rate == 0.58
        ));
    }

    #[test]
    fn ruleset_validate_accepts_research_options() {
        let cli = Cli::try_parse_from([
            "trading_system",
            "ruleset",
            "validate",
            "--limit",
            "100000",
            "--horizons",
            "5,8,10",
            "--payout-odds",
            "0.8",
            "--min-samples",
            "50",
            "--min-win-rate",
            "0.65",
        ])
        .expect("ruleset validate should accept research options");

        assert!(matches!(
            cli.command,
            Command::Ruleset {
                command: RulesetCommand::Validate {
                    limit: 100000,
                    horizons,
                    payout_odds,
                    min_samples: 50,
                    min_win_rate,
                    ..
                }
            } if horizons == vec![5, 8, 10] && payout_odds == 0.8 && min_win_rate == 0.65
        ));
    }

    #[test]
    fn ruleset_validate_accepts_trade_sim_mode_and_split_options() {
        let cli = Cli::try_parse_from([
            "trading_system",
            "ruleset",
            "validate",
            "--mode",
            "trade-sim",
            "--limit",
            "100000",
            "--risk-bps",
            "13",
            "--payout-r",
            "0.8",
            "--max-hold",
            "30",
            "--split-halves",
        ])
        .expect("ruleset validate should accept TP/SL mode options");

        assert!(matches!(
            cli.command,
            Command::Ruleset {
                command: RulesetCommand::Validate {
                    mode: RulesetValidationMode::TradeSim,
                    limit: 100000,
                    risk_bps,
                    payout_r,
                    max_hold,
                    split_halves: true,
                    ..
                }
            } if risk_bps == vec![13.0] && payout_r == 0.8 && max_hold == vec![30]
        ));
    }

    #[test]
    fn ruleset_validate_accepts_trade_sim_grid_mode() {
        let cli = Cli::try_parse_from([
            "trading_system",
            "ruleset",
            "validate",
            "--mode",
            "trade-sim-grid",
            "--limit",
            "100000",
            "--risk-bps",
            "12,13",
            "--max-hold",
            "20,30",
            "--payout-r",
            "0.8",
            "--split-halves",
        ])
        .expect("ruleset validate should accept named TP/SL grid options");

        assert!(matches!(
            cli.command,
            Command::Ruleset {
                command: RulesetCommand::Validate {
                    mode: RulesetValidationMode::TradeSimGrid,
                    risk_bps,
                    max_hold,
                    split_halves: true,
                    ..
                }
            } if risk_bps == vec![12.0, 13.0] && max_hold == vec![20, 30]
        ));
    }

    #[test]
    fn trade_sim_accepts_tp_sl_research_options() {
        let cli = Cli::try_parse_from([
            "trading_system",
            "trade-sim",
            "--limit",
            "200000",
            "--max-hold",
            "5",
            "--risk-bps",
            "10",
            "--payout-r",
            "0.8",
            "--min-samples",
            "100",
            "--min-win-rate",
            "0.65",
        ])
        .expect("trade-sim should accept TP/SL research options");

        assert!(matches!(
            cli.command,
            Command::TradeSim {
                limit: 200000,
                max_hold: 5,
                risk_bps,
                payout_r,
                min_samples: 100,
                min_win_rate,
                ..
            } if risk_bps == 10.0 && payout_r == 0.8 && min_win_rate == 0.65
        ));
    }

    #[test]
    fn trade_sim_grid_accepts_risk_and_hold_lists() {
        let cli = Cli::try_parse_from([
            "trading_system",
            "trade-sim-grid",
            "--limit",
            "200000",
            "--risk-bps",
            "6,8,10",
            "--max-hold",
            "3,5",
            "--payout-r",
            "0.8",
            "--candidate-jsonl",
            "logs/candidates.jsonl",
        ])
        .expect("trade-sim-grid should accept grid options");

        assert!(matches!(
            cli.command,
            Command::TradeSimGrid {
                limit: 200000,
                risk_bps,
                max_hold,
                payout_r,
                candidate_jsonl,
                ..
            } if risk_bps == vec![6.0, 8.0, 10.0]
                && max_hold == vec![3, 5]
                && payout_r == 0.8
                && candidate_jsonl == Some(PathBuf::from("logs/candidates.jsonl"))
        ));
    }

    #[test]
    fn microstructure_edge_accepts_research_report_options() {
        let cli = Cli::try_parse_from([
            "trading_system",
            "microstructure-edge",
            "--path",
            "logs/microstructure_markouts_v2.csv",
            "--horizon-sec",
            "600",
            "--research-action",
            "ABSORPTION_REVERSAL",
            "--payout-r",
            "0.8",
            "--min-samples",
            "300",
            "--top",
            "12",
            "--recent-hours",
            "6",
            "--window-hours",
            "2",
        ])
        .expect("microstructure-edge should accept report options");

        assert!(matches!(
            cli.command,
            Command::MicrostructureEdge {
                path: Some(path),
                horizon_sec: 600,
                research_action: Some(research_action),
                payout_r,
                min_samples: 300,
                top: 12,
                recent_hours: Some(6),
                window_hours: Some(2),
                include_low_quality: false,
                ..
            } if path == PathBuf::from("logs/microstructure_markouts_v2.csv")
                && research_action == "ABSORPTION_REVERSAL"
                && payout_r == 0.8
        ));
    }

    #[test]
    fn microstructure_edge_accepts_forward_window_options() {
        let cli = Cli::try_parse_from([
            "trading_system",
            "microstructure-edge",
            "--path",
            "logs/microstructure_markouts_v2.csv",
            "--schedule-seed",
            "42",
            "--slot-start-ms",
            "1783641600000",
            "--random-offset-minutes",
            "37",
            "--window-start-ms",
            "1783643820000",
            "--window-end-ms",
            "1783651020000",
            "--settlement-delay-sec",
            "600",
            "--finalized-at-ms",
            "1783651620000",
        ])
        .expect("microstructure-edge should accept forward window options");

        assert!(matches!(
            cli.command,
            Command::MicrostructureEdge {
                schedule_seed: Some(42),
                slot_start_ms: Some(1_783_641_600_000),
                random_offset_minutes: Some(37),
                window_start_ms: Some(1_783_643_820_000),
                window_end_ms: Some(1_783_651_020_000),
                settlement_delay_sec: 600,
                finalized_at_ms: Some(1_783_651_620_000),
                ..
            }
        ));
    }

    #[test]
    fn microstructure_edge_accepts_out_of_sample_split() {
        let cli = Cli::try_parse_from([
            "trading_system",
            "microstructure-edge",
            "--train-fraction",
            "0.7",
        ])
        .expect("microstructure-edge should accept train fraction");

        assert!(matches!(
            cli.command,
            Command::MicrostructureEdge {
                train_fraction: Some(value),
                ..
            } if (value - 0.7).abs() < f64::EPSILON
        ));
    }

    #[test]
    fn three_state_backtest_accepts_historical_options() {
        let cli = Cli::try_parse_from([
            "trading_system",
            "three-state-backtest",
            "--state-path",
            "logs/state.csv",
            "--markout-path",
            "logs/markout.csv",
            "--include-legacy",
            "--horizon-sec",
            "600",
            "--payout-r",
            "0.8",
            "--train-fraction",
            "0.7",
            "--output-json",
            "artifacts/backtest.json.gz",
        ])
        .expect("three-state-backtest should accept historical options");

        assert!(matches!(
            cli.command,
            Command::ThreeStateBacktest {
                state_path,
                markout_path,
                include_legacy: true,
                horizon_sec: 600,
                payout_r,
                train_fraction,
                output_json: Some(output_json),
                ..
            } if state_path == PathBuf::from("logs/state.csv")
                && markout_path == PathBuf::from("logs/markout.csv")
                && payout_r == 0.8
                && train_fraction == 0.7
                && output_json == PathBuf::from("artifacts/backtest.json.gz")
        ));
    }

    #[test]
    fn alpha_context_edge_accepts_realtime_context_options() {
        let cli = Cli::try_parse_from([
            "trading_system",
            "alpha-context-edge",
            "--path",
            "logs/alpha_context_markouts_v3.csv",
            "--recent-hours",
            "6",
            "--min-samples",
            "10",
            "--selected-only",
            "--top",
            "20",
        ])
        .expect("alpha-context-edge should accept realtime context options");

        assert!(matches!(
            cli.command,
            Command::AlphaContextEdge {
                path: Some(path),
                recent_hours: Some(6),
                min_samples: 10,
                selected_only: true,
                execution_allowed_only: false,
                top: 20,
                ..
            } if path == PathBuf::from("logs/alpha_context_markouts_v3.csv")
        ));
    }

    #[test]
    fn risk_report_accepts_paper_source_and_path() {
        let cli = Cli::try_parse_from([
            "trading_system",
            "risk-report",
            "--source",
            "paper",
            "--path",
            "logs/alpha_paper_settlements.csv",
        ])
        .expect("risk-report should accept paper source");

        assert!(matches!(
            cli.command,
            Command::RiskReport {
                source,
                path,
                ..
            } if source == "paper"
                && path == Some(PathBuf::from("logs/alpha_paper_settlements.csv"))
        ));
    }

    #[test]
    fn governance_evaluate_accepts_threshold_overrides() {
        let cli = Cli::try_parse_from([
            "trading_system",
            "governance",
            "evaluate",
            "--paper-csv",
            "logs/alpha_paper_settlements.csv",
            "--min-samples",
            "80",
            "--min-win-rate",
            "0.65",
            "--min-expectancy-r",
            "0.12",
            "--max-losing-streak",
            "5",
        ])
        .expect("governance evaluate should accept thresholds");

        assert!(matches!(
            cli.command,
            Command::Governance {
                command: GovernanceCommand::Evaluate {
                    paper_csv,
                    min_samples: Some(80),
                    min_win_rate,
                    min_expectancy_r,
                    max_losing_streak: Some(5),
                    ..
                }
            } if paper_csv == Some(PathBuf::from("logs/alpha_paper_settlements.csv"))
                && min_win_rate == Some(0.65)
                && min_expectancy_r == Some(0.12)
        ));
    }

    #[test]
    fn slo_report_accepts_jsonl_input() {
        let cli = Cli::try_parse_from([
            "trading_system",
            "slo",
            "report",
            "--input",
            "artifacts/slo/price.jsonl",
            "--feed",
            "price",
        ])
        .expect("slo report should accept input and feed");

        assert!(matches!(
            cli.command,
            Command::Slo {
                command: SloCommand::Report { input, feed }
            } if input == PathBuf::from("artifacts/slo/price.jsonl") && feed == "price"
        ));
    }

    #[test]
    fn replay_verify_accepts_decision_watermark() {
        let cli = Cli::try_parse_from([
            "trading_system",
            "replay",
            "verify",
            "--input",
            "logs/replay/strategy/events.jsonl",
            "--decision-receive-time-ms",
            "1234",
        ])
        .expect("replay verify should accept input and decision time");

        assert!(matches!(
            cli.command,
            Command::Replay {
                command:
                    ReplayCommand::Verify {
                        input,
                        decision_receive_time_ms: 1234
                    }
            } if input == PathBuf::from("logs/replay/strategy/events.jsonl")
        ));
    }

    #[test]
    fn ops_report_accepts_paper_csv_and_slo_dir() {
        let cli = Cli::try_parse_from([
            "trading_system",
            "ops-report",
            "--paper-csv",
            "logs/alpha_paper_settlements.csv",
            "--slo-dir",
            "artifacts/slo",
        ])
        .expect("ops-report should accept paper and slo paths");

        assert!(matches!(
            cli.command,
            Command::OpsReport {
                paper_csv,
                slo_dir,
                ..
            } if paper_csv == Some(PathBuf::from("logs/alpha_paper_settlements.csv"))
                && slo_dir == Some(PathBuf::from("artifacts/slo"))
        ));
    }

    #[test]
    fn daily_report_accepts_artifact_paths() {
        let cli = Cli::try_parse_from([
            "trading_system",
            "daily-report",
            "--paper-csv",
            "logs/alpha_paper_settlements.csv",
            "--slo-dir",
            "artifacts/slo",
            "--pending-json",
            "logs/alpha_paper_settlements.csv.pending.json",
            "--output",
            "artifacts/daily_reports/test.json",
        ])
        .expect("daily-report should accept artifact paths");

        assert!(matches!(
            cli.command,
            Command::DailyReport {
                paper_csv,
                slo_dir,
                pending_json,
                output,
                ..
            } if paper_csv == Some(PathBuf::from("logs/alpha_paper_settlements.csv"))
                && slo_dir == Some(PathBuf::from("artifacts/slo"))
                && pending_json == Some(PathBuf::from("logs/alpha_paper_settlements.csv.pending.json"))
                && output == Some(PathBuf::from("artifacts/daily_reports/test.json"))
        ));
    }
}
