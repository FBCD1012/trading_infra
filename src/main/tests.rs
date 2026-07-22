use clap::Parser;
use std::path::PathBuf;

use super::{
    Cli, Command, EntryModeArg, GovernanceCommand, LiquidityOutputMode, ReplayCommand,
    RulesetCommand, RulesetValidationMode, SloCommand, load_required_config,
    validate_liquidity_output_mode,
};

#[test]
fn explicit_malformed_config_fails_closed() {
    let path = std::env::temp_dir().join(format!(
        "trading-system-invalid-config-{}.yaml",
        std::process::id()
    ));
    std::fs::write(&path, "microstructure_freeze: [not-a-map\n").expect("write malformed config");

    let error = load_required_config(path.to_str().expect("utf8 path"))
        .expect_err("malformed config must fail closed");

    assert!(error.to_string().contains("failed to load config"));
    std::fs::remove_file(path).expect("remove malformed config");
}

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
fn polymarket_probability_accepts_asset_and_output_overrides() {
    let cli = Cli::try_parse_from([
        "trading_system",
        "polymarket-probability",
        "--asset-id",
        "yes-token",
        "--output",
        "logs/test-polymarket.csv",
    ])
    .expect("polymarket collector arguments should parse");

    assert!(matches!(
        cli.command,
        Command::PolymarketProbability {
            asset_ids,
            output: Some(path),
            ..
        } if asset_ids == vec!["yes-token"] && path == PathBuf::from("logs/test-polymarket.csv")
    ));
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
fn microstructure_freeze_update_accepts_forward_window_options() {
    let cli = Cli::try_parse_from([
        "trading_system",
        "microstructure-freeze-update",
        "--path",
        "logs/microstructure_markouts_v3.csv",
        "--window-id",
        "1783643820_1783651020",
        "--window-start-ms",
        "1783643820000",
        "--window-end-ms",
        "1783651020000",
        "--settlement-delay-sec",
        "600",
        "--finalized-at-ms",
        "1783651620000",
        "--state-path",
        "logs/frozen_microstructure_validation_v3.json",
        "--output-json",
        "artifacts/research_runs/frozen_validation/window.json",
    ])
    .expect("microstructure-freeze-update should accept finalized window options");

    assert!(matches!(
        cli.command,
        Command::MicrostructureFreezeUpdate {
            path: Some(path),
            window_id,
            window_start_ms: 1_783_643_820_000,
            window_end_ms: 1_783_651_020_000,
            settlement_delay_sec: 600,
            finalized_at_ms: 1_783_651_620_000,
            state_path: Some(state_path),
            output_json: Some(output_json),
            include_low_quality: false,
            ..
        } if path == PathBuf::from("logs/microstructure_markouts_v3.csv")
            && window_id == "1783643820_1783651020"
            && state_path == PathBuf::from("logs/frozen_microstructure_validation_v3.json")
            && output_json == PathBuf::from(
                "artifacts/research_runs/frozen_validation/window.json"
            )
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
            cluster_gap_sec: 600,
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
