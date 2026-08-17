use clap::Parser;
use std::path::PathBuf;

use super::{
    ArchiveGenerationCommand, Cli, Command, CrowdEntryJointPathCommand, EntryModeArg,
    FusionDatasetArg, GovernanceCommand, LiquidityOutputMode, ReplayCommand, RulesetCommand,
    SloCommand, TenMinuteM0Lead5mOosCommand, TenMinuteM2Command, TenMinuteM2OosCommand,
    TenMinuteM2ShadowCommand, TenMinuteM3V3Command, TenMinuteM4Command, TenMinuteM4OosCommand,
    TenMinutePathRiskCommand, TenMinutePathRiskOosCommand, load_required_config,
    research_paths_refer_same_location, validate_liquidity_output_mode,
};

#[test]
fn crowd_entry_forecast_cli_is_a_standalone_command() {
    let cli = Cli::try_parse_from([
        "trading_system",
        "crowd-entry-forecast",
        "--liquidity-url",
        "http://127.0.0.1:8787/v1/liquidity/snapshot",
        "--output-dir",
        "logs/crowd_entry_forecast",
    ])
    .expect("crowd entry forecast CLI should parse");

    assert!(matches!(
        cli.command,
        Command::CrowdEntryForecast {
            config,
            liquidity_url,
            output_dir,
        } if config == "config.yaml"
            && liquidity_url == "http://127.0.0.1:8787/v1/liquidity/snapshot"
            && output_dir == PathBuf::from("logs/crowd_entry_forecast")
    ));
}

#[test]
fn crowd_entry_joint_path_cli_separates_build_and_validate() {
    let build = Cli::try_parse_from([
        "trading_system",
        "crowd-entry-joint-path",
        "build",
        "--states",
        "states.csv",
        "--markouts",
        "markouts.csv",
        "--v5-samples",
        "v5.csv",
        "--candidate-artifact",
        "candidate.json",
        "--promoted-artifact",
        "promoted.json",
        "--report",
        "report.json",
    ])
    .expect("joint-path build CLI should parse");
    assert!(matches!(
        build.command,
        Command::CrowdEntryJointPath {
            command: CrowdEntryJointPathCommand::Build { .. }
        }
    ));

    let validate = Cli::try_parse_from([
        "trading_system",
        "crowd-entry-joint-path",
        "validate",
        "--artifact",
        "candidate.json",
    ])
    .expect("joint-path validate CLI should parse");
    assert!(matches!(
        validate.command,
        Command::CrowdEntryJointPath {
            command: CrowdEntryJointPathCommand::Validate { .. }
        }
    ));
}

#[test]
fn archive_generation_cli_separates_plan_run_and_verify() {
    let run = Cli::try_parse_from([
        "trading_system",
        "archive-generation",
        "run",
        "--run-id",
        "engine-v7",
        "--start-after",
    ])
    .expect("archive run should parse");
    assert!(matches!(
        run.command,
        Command::ArchiveGeneration {
            command: ArchiveGenerationCommand::Run {
                run_id: Some(id),
                start_after: true,
                ..
            }
        } if id == "engine-v7"
    ));

    assert!(
        Cli::try_parse_from([
            "trading_system",
            "archive-generation",
            "plan",
            "--start-after"
        ])
        .is_err(),
        "plan must never accept the startup flag"
    );
}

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

#[cfg(unix)]
#[test]
fn research_path_comparison_resolves_parent_segments_and_symlinks() {
    let root = std::env::temp_dir().join(format!(
        "trading-system-path-alias-{}-{}",
        std::process::id(),
        chrono::Utc::now().timestamp_nanos_opt().unwrap_or_default()
    ));
    let real = root.join("real");
    let alias = root.join("alias");
    std::fs::create_dir_all(&real).expect("create real directory");
    std::os::unix::fs::symlink(&real, &alias).expect("create path alias");

    let same = research_paths_refer_same_location(
        &real.join("nested/../state.json"),
        &alias.join("state.json"),
    )
    .expect("compare paths");

    std::fs::remove_dir_all(&root).expect("remove fixture");
    assert!(same);
}

#[test]
fn run_accepts_quiet_startup_flag() {
    let cli = Cli::try_parse_from(["trading_system", "run", "--quiet-startup"])
        .expect("run should accept --quiet-startup");

    assert!(matches!(cli.command, Command::Run { .. }));
}

#[test]
fn settlement_trace_cli_accepts_id_and_database_override() {
    let cli = Cli::try_parse_from([
        "trading_system",
        "settlement-trace",
        "--id",
        "alpha_paper:s1",
        "--database",
        "logs/test.sqlite3",
        "--json",
    ])
    .expect("settlement trace arguments should parse");

    assert!(matches!(
        cli.command,
        Command::SettlementTrace {
            id,
            database: Some(path),
            json: true,
            ..
        } if id == "alpha_paper:s1" && path == PathBuf::from("logs/test.sqlite3")
    ));
}

#[test]
fn settlement_check_cli_accepts_database_override() {
    let cli = Cli::try_parse_from([
        "trading_system",
        "settlement-check",
        "--database",
        "logs/test.sqlite3",
        "--json",
    ])
    .expect("settlement check arguments should parse");

    assert!(matches!(
        cli.command,
        Command::SettlementCheck {
            database: Some(path),
            json: true,
            ..
        } if path == PathBuf::from("logs/test.sqlite3")
    ));
}

#[test]
fn settlement_maintain_cli_requires_explicit_compaction() {
    let cleanup = Cli::try_parse_from([
        "trading_system",
        "settlement-maintain",
        "--database",
        "logs/test.sqlite3",
        "--retention-days",
        "7",
        "--batch-size",
        "1000",
    ])
    .expect("settlement maintenance arguments should parse");
    assert!(matches!(
        cleanup.command,
        Command::SettlementMaintain {
            database: Some(path),
            retention_days: 7,
            batch_size: 1_000,
            compact: false,
            ..
        } if path == PathBuf::from("logs/test.sqlite3")
    ));

    let compact = Cli::try_parse_from([
        "trading_system",
        "settlement-maintain",
        "--database",
        "logs/test.sqlite3",
        "--compact",
    ])
    .expect("explicit settlement compaction should parse");
    assert!(matches!(
        compact.command,
        Command::SettlementMaintain { compact: true, .. }
    ));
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
fn optimize_accepts_quality_thresholds() {
    let cli = Cli::try_parse_from([
        "trading_system",
        "optimize",
        "--limit",
        "500",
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
            min_samples: 12,
            min_win_rate,
            ..
        } if min_win_rate == 0.58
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
                min_samples: 50,
                min_win_rate,
                ..
            }
        } if min_win_rate == 0.65
    ));
}

#[test]
fn cli_rejects_removed_tp_sl_commands_and_ruleset_modes() {
    for args in [
        vec!["trading_system", "trade-sim"],
        vec!["trading_system", "trade-sim-grid"],
        vec![
            "trading_system",
            "ruleset",
            "validate",
            "--mode",
            "trade-sim",
        ],
        vec![
            "trading_system",
            "ruleset",
            "validate",
            "--mode",
            "trade-sim-grid",
        ],
        vec![
            "trading_system",
            "optimize",
            "--entry-mode",
            "structure-entry",
        ],
    ] {
        assert!(
            Cli::try_parse_from(args.clone()).is_err(),
            "removed TP/SL CLI path was still accepted: {args:?}"
        );
    }
}

#[test]
fn fixed_event_research_cli_rejects_variable_horizon_and_payout() {
    for args in [
        vec![
            "trading_system",
            "microstructure-edge",
            "--horizon-sec",
            "300",
        ],
        vec!["trading_system", "microstructure-edge", "--payout-r", "1.0"],
        vec![
            "trading_system",
            "three-state-backtest",
            "--horizon-sec",
            "300",
        ],
        vec![
            "trading_system",
            "three-state-backtest",
            "--payout-r",
            "1.0",
        ],
        vec![
            "trading_system",
            "alpha-context-edge",
            "--horizon-sec",
            "300",
        ],
        vec!["trading_system", "alpha-context-edge", "--payout-r", "1.0"],
        vec!["trading_system", "optimize", "--horizon", "5"],
        vec!["trading_system", "optimize", "--payout-odds", "1.0"],
        vec![
            "trading_system",
            "ruleset",
            "validate",
            "--horizons",
            "5,10",
        ],
        vec![
            "trading_system",
            "ruleset",
            "validate",
            "--payout-odds",
            "1.0",
        ],
    ] {
        assert!(
            Cli::try_parse_from(args.clone()).is_err(),
            "fixed event-contract command accepted variable settlement terms: {args:?}"
        );
    }
}

#[test]
fn microstructure_edge_accepts_research_report_options() {
    let cli = Cli::try_parse_from([
        "trading_system",
        "microstructure-edge",
        "--path",
        "logs/microstructure_markouts_v2.csv",
        "--research-action",
        "ABSORPTION_REVERSAL",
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
            research_action: Some(research_action),
            min_samples: 300,
            top: 12,
            recent_hours: Some(6),
            window_hours: Some(2),
            include_low_quality: false,
            ..
        } if path == PathBuf::from("logs/microstructure_markouts_v2.csv")
            && research_action == "ABSORPTION_REVERSAL"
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
        "logs/microstructure_markouts_v4.csv",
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
        } if path == PathBuf::from("logs/microstructure_markouts_v4.csv")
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
fn microstructure_asof_reversal_accepts_window_and_horizon_options() {
    let cli = Cli::try_parse_from([
        "trading_system",
        "microstructure-asof-reversal",
        "--path",
        "logs/microstructure_markouts_v4.csv",
        "--horizons-sec",
        "30,60,180,600",
        "--window-start-ms",
        "1783643820000",
        "--window-end-ms",
        "1783651020000",
        "--history-hours",
        "72",
        "--output-json",
        "artifacts/research_runs/asof.json",
    ])
    .expect("as-of reversal command should accept research options");

    assert!(matches!(
        cli.command,
        Command::MicrostructureAsofReversal {
            path: Some(path),
            horizons_sec,
            window_start_ms: Some(1_783_643_820_000),
            window_end_ms: Some(1_783_651_020_000),
            history_hours: 72,
            output_json: Some(output_json),
            ..
        } if path == PathBuf::from("logs/microstructure_markouts_v4.csv")
            && horizons_sec == "30,60,180,600"
            && output_json == PathBuf::from("artifacts/research_runs/asof.json")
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
            train_fraction,
            output_json: Some(output_json),
            ..
        } if state_path == PathBuf::from("logs/state.csv")
            && markout_path == PathBuf::from("logs/markout.csv")
            && train_fraction == 0.7
            && output_json == PathBuf::from("artifacts/backtest.json.gz")
    ));
}

#[test]
fn ten_minute_pricing_report_accepts_validation_options() {
    let cli = Cli::try_parse_from([
        "trading_system",
        "ten-minute-pricing-report",
        "--path",
        "logs/ten_minute_pricing_markouts_v2.csv",
        "--train-fraction",
        "0.7",
        "--ece-bins",
        "12",
        "--bootstrap-iterations",
        "3000",
        "--output-json",
        "artifacts/ten_minute_pricing.json.gz",
    ])
    .expect("ten-minute-pricing-report should accept validation options");

    assert!(matches!(
        cli.command,
        Command::TenMinutePricingReport {
            path: Some(path),
            train_fraction,
            ece_bins: 12,
            bootstrap_iterations: 3_000,
            output_json: Some(output_json),
            ..
        } if path == PathBuf::from("logs/ten_minute_pricing_markouts_v2.csv")
            && train_fraction == 0.7
            && output_json == PathBuf::from("artifacts/ten_minute_pricing.json.gz")
    ));
}

#[test]
fn ten_minute_m2_accepts_independent_research_commands() {
    let dataset = Cli::try_parse_from([
        "trading_system",
        "ten-minute-m2",
        "dataset",
        "--markouts",
        "markouts.csv",
        "--microstructure",
        "micro.csv",
        "--output",
        "dataset.json",
    ])
    .expect("parse M2 dataset command");
    assert!(matches!(dataset.command, Command::TenMinuteM2 {
        command: TenMinuteM2Command::Dataset {
            markouts,
            microstructure,
            output,
            max_markout_lag_ms: 5_000,
            ..
        }
    } if markouts == PathBuf::from("markouts.csv")
        && microstructure == PathBuf::from("micro.csv")
        && output == PathBuf::from("dataset.json")));

    let train = Cli::try_parse_from([
        "trading_system",
        "ten-minute-m2",
        "train",
        "--dataset",
        "dataset.json",
        "--output-dir",
        "artifacts/m2",
    ])
    .expect("parse M2 train command");
    assert!(matches!(train.command, Command::TenMinuteM2 {
        command: TenMinuteM2Command::Train { dataset, output_dir, .. }
    } if dataset == PathBuf::from("dataset.json") && output_dir == PathBuf::from("artifacts/m2")));

    let status = Cli::try_parse_from([
        "trading_system",
        "ten-minute-m2",
        "status",
        "--output-dir",
        "artifacts/m2",
    ])
    .expect("parse M2 status command");
    assert!(matches!(status.command, Command::TenMinuteM2 {
        command: TenMinuteM2Command::Status { output_dir }
    } if output_dir == PathBuf::from("artifacts/m2")));
}

#[test]
fn ten_minute_m4_accepts_isolated_train_and_status_commands() {
    let train = Cli::try_parse_from([
        "trading_system",
        "ten-minute-m4",
        "train",
        "--markouts",
        "markouts.csv",
        "--microstructure",
        "micro.csv",
        "--m2-models-dir",
        "models",
        "--v3-candidate",
        "v3.json",
        "--output-dir",
        "m4-run",
    ])
    .expect("parse M4 train");
    assert!(matches!(train.command, Command::TenMinuteM4 {
        command: TenMinuteM4Command::Train {
            markouts,
            microstructure,
            m2_models_dir,
            v3_candidate,
            output_dir,
            holdout_events: 120,
        }
    } if markouts == PathBuf::from("markouts.csv")
        && microstructure == PathBuf::from("micro.csv")
        && m2_models_dir == PathBuf::from("models")
        && v3_candidate == PathBuf::from("v3.json")
        && output_dir == PathBuf::from("m4-run")));

    let status = Cli::try_parse_from([
        "trading_system",
        "ten-minute-m4",
        "status",
        "--output-dir",
        "m4-run",
    ])
    .expect("parse M4 status");
    assert!(matches!(status.command, Command::TenMinuteM4 {
        command: TenMinuteM4Command::Status { output_dir }
    } if output_dir == PathBuf::from("m4-run")));
}

#[test]
fn ten_minute_m4_accepts_isolated_recovery_commands() {
    let recover = Cli::try_parse_from([
        "trading_system",
        "ten-minute-m4",
        "recover",
        "--markouts",
        "markouts.csv",
        "--microstructure",
        "micro-a.csv",
        "--microstructure",
        "micro-b.csv",
        "--future-oos-events",
        "future.csv",
        "--m2-models-dir",
        "models",
        "--output-dir",
        "m4-recovery",
    ])
    .expect("parse M4 recover");
    assert!(matches!(recover.command, Command::TenMinuteM4 {
        command: TenMinuteM4Command::Recover {
            markouts,
            microstructure,
            future_oos_events,
            m2_models_dir,
            output_dir,
        }
    } if markouts == PathBuf::from("markouts.csv")
        && microstructure == vec![PathBuf::from("micro-a.csv"), PathBuf::from("micro-b.csv")]
        && future_oos_events == PathBuf::from("future.csv")
        && m2_models_dir == PathBuf::from("models")
        && output_dir == PathBuf::from("m4-recovery")));

    let train = Cli::try_parse_from([
        "trading_system",
        "ten-minute-m4",
        "train-recovered",
        "--recovery-dir",
        "m4-recovery",
    ])
    .expect("parse M4 recovered training");
    assert!(matches!(train.command, Command::TenMinuteM4 {
        command: TenMinuteM4Command::TrainRecovered { recovery_dir, holdout_events: 120 }
    } if recovery_dir == PathBuf::from("m4-recovery")));

    let status = Cli::try_parse_from([
        "trading_system",
        "ten-minute-m4",
        "recovery-status",
        "--output-dir",
        "m4-recovery",
    ])
    .expect("parse M4 recovery status");
    assert!(matches!(status.command, Command::TenMinuteM4 {
        command: TenMinuteM4Command::RecoveryStatus { output_dir }
    } if output_dir == PathBuf::from("m4-recovery")));
}

#[test]
fn ten_minute_m4_accepts_dual_head_commands() {
    let train = Cli::try_parse_from([
        "trading_system",
        "ten-minute-m4",
        "train-dual-head",
        "--recovery-dir",
        "m4-recovery",
    ])
    .expect("parse M4 dual-head training");
    assert!(matches!(train.command, Command::TenMinuteM4 {
        command: TenMinuteM4Command::TrainDualHead { recovery_dir, holdout_events: 120 }
    } if recovery_dir == PathBuf::from("m4-recovery")));

    let status = Cli::try_parse_from([
        "trading_system",
        "ten-minute-m4",
        "dual-head-status",
        "--output-dir",
        "m4-recovery",
    ])
    .expect("parse M4 dual-head status");
    assert!(matches!(status.command, Command::TenMinuteM4 {
        command: TenMinuteM4Command::DualHeadStatus { output_dir }
    } if output_dir == PathBuf::from("m4-recovery")));
}

#[test]
fn ten_minute_m4_accepts_future_oos_lifecycle() {
    let init = Cli::try_parse_from([
        "trading_system",
        "ten-minute-m4",
        "oos",
        "init",
        "--source-dir",
        "logs/m2-oos",
        "--model",
        "m4.json",
        "--output-dir",
        "logs/m4-oos",
    ])
    .expect("parse M4 OOS init");
    assert!(matches!(init.command, Command::TenMinuteM4 {
        command: TenMinuteM4Command::Oos {
            command: TenMinuteM4OosCommand::Init { source_dir, model, output_dir }
        }
    } if source_dir == PathBuf::from("logs/m2-oos")
        && model == PathBuf::from("m4.json")
        && output_dir == PathBuf::from("logs/m4-oos")));

    for action in ["update", "status"] {
        let parsed = Cli::try_parse_from([
            "trading_system",
            "ten-minute-m4",
            "oos",
            action,
            "--output-dir",
            "logs/m4-oos",
        ])
        .expect("parse M4 OOS command");
        assert!(match (action, parsed.command) {
            (
                "update",
                Command::TenMinuteM4 {
                    command:
                        TenMinuteM4Command::Oos {
                            command: TenMinuteM4OosCommand::Update { output_dir },
                        },
                },
            ) => output_dir == PathBuf::from("logs/m4-oos"),
            (
                "status",
                Command::TenMinuteM4 {
                    command:
                        TenMinuteM4Command::Oos {
                            command: TenMinuteM4OosCommand::Status { output_dir },
                        },
                },
            ) => output_dir == PathBuf::from("logs/m4-oos"),
            _ => false,
        });
    }
}

#[test]
fn ten_minute_m2_oos_accepts_init_update_and_status_commands() {
    let init = Cli::try_parse_from([
        "trading_system",
        "ten-minute-m2",
        "oos",
        "init",
        "--markouts",
        "markouts.csv",
        "--microstructure",
        "micro.csv",
        "--models-dir",
        "artifacts/m2-v2/models",
        "--output-dir",
        "logs/m2-oos-v2",
    ])
    .expect("parse M2 OOS init");
    assert!(matches!(init.command, Command::TenMinuteM2 {
        command: TenMinuteM2Command::Oos {
            command: TenMinuteM2OosCommand::Init { markouts, microstructure, models_dir, output_dir }
        }
    } if markouts == PathBuf::from("markouts.csv")
        && microstructure == PathBuf::from("micro.csv")
        && models_dir == PathBuf::from("artifacts/m2-v2/models")
        && output_dir == PathBuf::from("logs/m2-oos-v2")));

    let update = Cli::try_parse_from([
        "trading_system",
        "ten-minute-m2",
        "oos",
        "update",
        "--output-dir",
        "logs/m2-oos-v2",
    ])
    .expect("parse M2 OOS update");
    assert!(matches!(update.command, Command::TenMinuteM2 {
        command: TenMinuteM2Command::Oos {
            command: TenMinuteM2OosCommand::Update { output_dir }
        }
    } if output_dir == PathBuf::from("logs/m2-oos-v2")));

    let status = Cli::try_parse_from([
        "trading_system",
        "ten-minute-m2",
        "oos",
        "status",
        "--output-dir",
        "logs/m2-oos-v2",
    ])
    .expect("parse M2 OOS status");
    assert!(matches!(status.command, Command::TenMinuteM2 {
        command: TenMinuteM2Command::Oos {
            command: TenMinuteM2OosCommand::Status { output_dir }
        }
    } if output_dir == PathBuf::from("logs/m2-oos-v2")));
}

#[test]
fn ten_minute_m2_shadow_accepts_update_and_read_only_status_commands() {
    let update = Cli::try_parse_from([
        "trading_system",
        "ten-minute-m2",
        "shadow",
        "update",
        "--output-dir",
        "logs/m2-oos-v2",
        "--samples",
        "logs/ten_minute_pricing_samples_v4.csv",
    ])
    .expect("parse M2 shadow update");
    assert!(matches!(update.command, Command::TenMinuteM2 {
        command: TenMinuteM2Command::Shadow {
            command: TenMinuteM2ShadowCommand::Update { output_dir, samples }
        }
    } if output_dir == PathBuf::from("logs/m2-oos-v2")
        && samples == PathBuf::from("logs/ten_minute_pricing_samples_v4.csv")));

    let status = Cli::try_parse_from([
        "trading_system",
        "ten-minute-m2",
        "shadow",
        "status",
        "--output-dir",
        "logs/m2-oos-v2",
    ])
    .expect("parse M2 shadow status");
    assert!(matches!(status.command, Command::TenMinuteM2 {
        command: TenMinuteM2Command::Shadow {
            command: TenMinuteM2ShadowCommand::Status { output_dir }
        }
    } if output_dir == PathBuf::from("logs/m2-oos-v2")));
}

#[test]
fn parses_ten_minute_m3_v3_commands() {
    let fit_v3_1 = Cli::try_parse_from([
        "trading_system",
        "ten-minute-m2",
        "calibrate-v3",
        "fit-v3-1",
        "--source-v2-dir",
        "logs/m2-v2",
        "--output-dir",
        "artifacts/m3-v3-1",
        "--cutoff-ms",
        "123456",
    ])
    .expect("parse M3 v3.1 fit");
    assert!(matches!(fit_v3_1.command, Command::TenMinuteM2 {
        command: TenMinuteM2Command::CalibrateV3 {
            command: TenMinuteM3V3Command::FitV31 { source_v2_dir, output_dir, cutoff_ms: 123456, .. }
        }
    } if source_v2_dir == PathBuf::from("logs/m2-v2")
        && output_dir == PathBuf::from("artifacts/m3-v3-1")));

    let fit = Cli::try_parse_from([
        "trading_system",
        "ten-minute-m2",
        "calibrate-v3",
        "fit",
        "--source-v2-dir",
        "logs/m2-v2",
        "--output-dir",
        "artifacts/m3-v3",
        "--cutoff-ms",
        "123456",
    ])
    .expect("parse M3 v3 fit");
    assert!(matches!(fit.command, Command::TenMinuteM2 {
        command: TenMinuteM2Command::CalibrateV3 {
            command: TenMinuteM3V3Command::Fit { source_v2_dir, output_dir, cutoff_ms: 123456, .. }
        }
    } if source_v2_dir == PathBuf::from("logs/m2-v2")
        && output_dir == PathBuf::from("artifacts/m3-v3")));

    let init = Cli::try_parse_from([
        "trading_system",
        "ten-minute-m2",
        "calibrate-v3",
        "init",
        "--candidate-dir",
        "artifacts/m3-v3",
        "--source-v2-dir",
        "logs/m2-v2",
        "--output-dir",
        "logs/m3-v3-oos",
    ])
    .expect("parse M3 v3 init");
    assert!(matches!(init.command, Command::TenMinuteM2 {
        command: TenMinuteM2Command::CalibrateV3 {
            command: TenMinuteM3V3Command::Init { candidate_dir, source_v2_dir, output_dir }
        }
    } if candidate_dir == PathBuf::from("artifacts/m3-v3")
        && source_v2_dir == PathBuf::from("logs/m2-v2")
        && output_dir == PathBuf::from("logs/m3-v3-oos")));

    for operation in ["update", "status"] {
        Cli::try_parse_from([
            "trading_system",
            "ten-minute-m2",
            "calibrate-v3",
            operation,
            "--output-dir",
            "logs/m3-v3-oos",
        ])
        .unwrap_or_else(|error| panic!("parse M3 v3 {operation}: {error}"));
    }
}

#[test]
fn ten_minute_path_risk_is_a_standalone_train_and_status_command() {
    let train = Cli::try_parse_from([
        "trading_system",
        "ten-minute-path-risk",
        "train",
        "--markouts",
        "markouts.csv",
        "--microstructure",
        "micro.csv",
        "--output-dir",
        "artifacts/path-risk-v1",
    ])
    .expect("parse PathRisk train command");
    assert!(matches!(train.command, Command::TenMinutePathRisk {
        command: TenMinutePathRiskCommand::Train {
            markouts,
            microstructure,
            output_dir,
            min_windows_per_phase: 240,
            ..
        }
    } if markouts == PathBuf::from("markouts.csv")
        && microstructure == PathBuf::from("micro.csv")
        && output_dir == PathBuf::from("artifacts/path-risk-v1")));

    let status = Cli::try_parse_from([
        "trading_system",
        "ten-minute-path-risk",
        "status",
        "--artifact",
        "artifacts/path-risk-v1/path_risk_v1.json",
    ])
    .expect("parse PathRisk status command");
    assert!(matches!(status.command, Command::TenMinutePathRisk {
        command: TenMinutePathRiskCommand::Status { artifact }
    } if artifact == PathBuf::from("artifacts/path-risk-v1/path_risk_v1.json")));

    let oos = Cli::try_parse_from([
        "trading_system",
        "ten-minute-path-risk",
        "oos",
        "update",
        "--output-dir",
        "artifacts/path-risk-oos-v1",
    ])
    .expect("parse PathRisk OOS update command");
    assert!(matches!(oos.command, Command::TenMinutePathRisk {
        command: TenMinutePathRiskCommand::Oos {
            command: TenMinutePathRiskOosCommand::Update { output_dir }
        }
    } if output_dir == PathBuf::from("artifacts/path-risk-oos-v1")));
}

#[test]
fn parses_path_shape_structural_oos_init() {
    let cli = Cli::try_parse_from([
        "trading_system",
        "ten-minute-path-risk",
        "oos",
        "init-structural",
        "--candidate",
        "artifacts/path-shape.json",
        "--samples",
        "logs/path-shape-samples.csv",
        "--markouts",
        "logs/path-shape-markouts.csv",
        "--microstructure",
        "logs/path-shape-microstructure.csv",
        "--output-dir",
        "artifacts/path-shape-oos",
    ])
    .expect("parse standalone Path-Shape structural OOS init");

    assert!(matches!(cli.command, Command::TenMinutePathRisk {
        command: TenMinutePathRiskCommand::Oos {
            command: TenMinutePathRiskOosCommand::InitStructural {
                candidate,
                samples,
                markouts,
                microstructure,
                output_dir,
            }
        }
    } if candidate == PathBuf::from("artifacts/path-shape.json")
        && samples == PathBuf::from("logs/path-shape-samples.csv")
        && markouts == PathBuf::from("logs/path-shape-markouts.csv")
        && microstructure == PathBuf::from("logs/path-shape-microstructure.csv")
        && output_dir == PathBuf::from("artifacts/path-shape-oos")));
}

#[test]
fn ten_minute_path_risk_l2_sweep_accepts_fixed_penalties() {
    let cli = Cli::try_parse_from([
        "trading_system",
        "ten-minute-path-risk",
        "l2-sweep",
        "--l2",
        "0.1",
        "--l2",
        "0.3",
        "--l2",
        "1.0",
        "--l2",
        "3.0",
        "--output-dir",
        "artifacts/path-risk-l2",
    ])
    .expect("parse PathRisk L2 sweep");

    assert!(matches!(cli.command, Command::TenMinutePathRisk {
        command: TenMinutePathRiskCommand::L2Sweep {
            l2,
            output_dir,
            min_windows_per_phase: 220,
            optimization_iterations: 1_200,
            ..
        }
    } if l2 == vec![0.1, 0.3, 1.0, 3.0]
        && output_dir == PathBuf::from("artifacts/path-risk-l2")));
}

#[test]
fn parses_ten_minute_path_risk_structural_sweep() {
    let cli = Cli::try_parse_from([
        "trading_system",
        "ten-minute-path-risk",
        "structural-sweep",
        "--output-dir",
        "artifacts/path-risk-structural",
    ])
    .expect("parse PathRisk structural sweep");

    assert!(matches!(cli.command, Command::TenMinutePathRisk {
        command: TenMinutePathRiskCommand::StructuralSweep {
            output_dir,
            min_training_windows: 220,
            requested_folds: 3,
            optimization_iterations: 1_200,
            l2,
            min_aggregate_improvement,
            max_coverage_error,
            ..
        }
    } if output_dir == PathBuf::from("artifacts/path-risk-structural")
        && l2 == 0.1
        && min_aggregate_improvement == 0.01
        && max_coverage_error == 0.08));
}

#[test]
fn parses_ten_minute_path_shape_calibration() {
    let cli = Cli::try_parse_from([
        "trading_system",
        "ten-minute-path-risk",
        "calibrate-shape",
        "--output-dir",
        "artifacts/path-shape-calibration",
    ])
    .expect("parse Path-Shape calibration");

    assert!(matches!(cli.command, Command::TenMinutePathRisk {
        command: TenMinutePathRiskCommand::CalibrateShape {
            output_dir,
            min_training_windows: 220,
            requested_folds: 3,
            calibration_fraction,
            min_calibration_windows: 40,
            l2,
            min_aggregate_improvement,
            max_coverage_error,
            max_raw_regression,
            ..
        }
    } if output_dir == PathBuf::from("artifacts/path-shape-calibration")
        && calibration_fraction == 0.20
        && l2 == 0.1
        && min_aggregate_improvement == 0.01
        && max_coverage_error == 0.08
        && max_raw_regression == 0.005));
}

#[test]
fn ten_minute_m0_train_accepts_reproducible_artifact_overrides() {
    let cli = Cli::try_parse_from([
        "trading_system",
        "ten-minute-m0-train",
        "--config",
        "research.yaml",
        "--path",
        "logs/ten_minute_pricing_markouts_v4.csv",
        "--internal-model",
        "artifacts/m0-internal.json",
        "--poly-model",
        "artifacts/m0-poly.json",
        "--validation-state",
        "artifacts/m0-validation.json",
    ])
    .expect("ten-minute-m0-train should accept artifact overrides");

    assert!(matches!(
        cli.command,
        Command::TenMinuteM0Train {
            config,
            path: Some(path),
            dataset_dir: None,
            internal_model: Some(internal_model),
            poly_model: Some(poly_model),
            validation_state: Some(validation_state),
            ..
        } if config == "research.yaml"
            && path == PathBuf::from("logs/ten_minute_pricing_markouts_v4.csv")
            && internal_model == PathBuf::from("artifacts/m0-internal.json")
            && poly_model == PathBuf::from("artifacts/m0-poly.json")
            && validation_state == PathBuf::from("artifacts/m0-validation.json")
    ));
}

#[test]
fn ten_minute_m0_train_accepts_verified_dataset_directory() {
    let cli = Cli::try_parse_from([
        "trading_system",
        "ten-minute-m0-train",
        "--config",
        "research.yaml",
        "--dataset-dir",
        "artifacts/research_runs/m0-canonical",
    ])
    .expect("ten-minute-m0-train should accept a canonical dataset directory");

    assert!(matches!(
        cli.command,
        Command::TenMinuteM0Train {
            config,
            path: None,
            dataset_dir: Some(dataset_dir),
            ..
        } if config == "research.yaml"
            && dataset_dir == PathBuf::from("artifacts/research_runs/m0-canonical")
    ));
}

#[test]
fn parse_ten_minute_m0_build_dataset() {
    let cli = Cli::try_parse_from([
        "trading_system",
        "ten-minute-m0-build-dataset",
        "--config",
        "research.yaml",
        "--settlement-db",
        "logs/settlement.sqlite3",
        "--markouts",
        "logs/markouts.csv",
        "--microstructure-samples",
        "logs/states.csv",
        "--depth-behavior",
        "logs/behavior.csv",
        "--depth-delta",
        "logs/depth.csv",
        "--depth-compact-root",
        "artifacts/research_streams/depth_compact_v1",
        "--output-dir",
        "artifacts/research_runs",
        "--dataset-id",
        "m0-fixture",
        "--cutoff-ms",
        "1800000000000",
    ])
    .expect("M0 dataset builder should accept reproducible source overrides");

    assert!(matches!(
        cli.command,
        Command::TenMinuteM0BuildDataset {
            config,
            settlement_db: Some(settlement_db),
            markouts: Some(markouts),
            microstructure_samples: Some(microstructure_samples),
            depth_behavior: Some(depth_behavior),
            depth_delta: Some(depth_delta),
            depth_compact_root: Some(depth_compact_root),
            output_dir: Some(output_dir),
            dataset_id: Some(dataset_id),
            cutoff_ms: Some(1_800_000_000_000),
        } if config == "research.yaml"
            && settlement_db == PathBuf::from("logs/settlement.sqlite3")
            && markouts == PathBuf::from("logs/markouts.csv")
            && microstructure_samples == PathBuf::from("logs/states.csv")
            && depth_behavior == PathBuf::from("logs/behavior.csv")
            && depth_delta == PathBuf::from("logs/depth.csv")
            && depth_compact_root == PathBuf::from("artifacts/research_streams/depth_compact_v1")
            && output_dir == PathBuf::from("artifacts/research_runs")
            && dataset_id == "m0-fixture"
    ));
}

#[test]
fn ten_minute_m0_probability_accepts_read_only_monitor_options() {
    let cli = Cli::try_parse_from([
        "trading_system",
        "ten-minute-m0-probability",
        "--config",
        "research.yaml",
        "--once",
        "--interval-ms",
        "750",
    ])
    .expect("ten-minute-m0-probability should accept monitor options");

    assert!(matches!(
        cli.command,
        Command::TenMinuteM0Probability {
            config,
            once: true,
            interval_ms: 750,
        } if config == "research.yaml"
    ));
}

#[test]
fn parse_ten_minute_m0_build_lead5m_dataset() {
    let cli = Cli::try_parse_from([
        "trading_system",
        "ten-minute-m0-build-lead5m-dataset",
        "--core-dataset-dir",
        "artifacts/research_runs/canonical-core",
        "--poly-markouts",
        "logs/poly_two_leg_markouts_v4.csv",
        "--output-dir",
        "artifacts/ten_minute_m0/lead5m",
        "--dataset-id",
        "lead5m-fixture",
        "--max-capture-delay-ms",
        "2000",
        "--max-quote-age-ms",
        "1500",
    ])
    .expect("Lead5m builder options");

    assert!(matches!(
        cli.command,
        Command::TenMinuteM0BuildLead5mDataset {
            core_dataset_dir,
            poly_markouts,
            output_dir,
            dataset_id,
            max_capture_delay_ms: 2_000,
            max_quote_age_ms: 1_500,
        } if core_dataset_dir == PathBuf::from("artifacts/research_runs/canonical-core")
            && poly_markouts == PathBuf::from("logs/poly_two_leg_markouts_v4.csv")
            && output_dir == PathBuf::from("artifacts/ten_minute_m0/lead5m")
            && dataset_id == "lead5m-fixture"
    ));
}

#[test]
fn lead5m_oos_cli_parses_init_update_and_status() {
    let init = Cli::try_parse_from([
        "trading_system",
        "ten-minute-m0-lead5m-oos",
        "init",
        "--reference-dataset-dir",
        "artifacts/lead-reference",
        "--poly-markouts",
        "logs/poly.csv",
        "--output-dir",
        "artifacts/lead-future",
        "--freeze-at-ms",
        "1800000000000",
        "--max-spread",
        "0.07",
    ])
    .expect("Lead5m OOS init options");
    assert!(matches!(
        init.command,
        Command::TenMinuteM0Lead5mOos {
            command: TenMinuteM0Lead5mOosCommand::Init {
                reference_dataset_dir,
                poly_markouts,
                output_dir,
                freeze_at_ms: Some(1_800_000_000_000),
                max_spread,
            }
        } if reference_dataset_dir == PathBuf::from("artifacts/lead-reference")
            && poly_markouts == PathBuf::from("logs/poly.csv")
            && output_dir == PathBuf::from("artifacts/lead-future")
            && (max_spread - 0.07).abs() < f64::EPSILON
    ));

    let update = Cli::try_parse_from([
        "trading_system",
        "ten-minute-m0-lead5m-oos",
        "update",
        "--poly-markouts",
        "logs/poly.csv",
        "--output-dir",
        "artifacts/lead-future",
    ])
    .expect("Lead5m OOS update options");
    assert!(matches!(
        update.command,
        Command::TenMinuteM0Lead5mOos {
            command: TenMinuteM0Lead5mOosCommand::Update {
                poly_markouts,
                output_dir,
            }
        } if poly_markouts == PathBuf::from("logs/poly.csv")
            && output_dir == PathBuf::from("artifacts/lead-future")
    ));

    let status = Cli::try_parse_from([
        "trading_system",
        "ten-minute-m0-lead5m-oos",
        "status",
        "--output-dir",
        "artifacts/lead-future",
        "--watch",
        "--interval-ms",
        "750",
    ])
    .expect("Lead5m OOS status options");
    assert!(matches!(
        status.command,
        Command::TenMinuteM0Lead5mOos {
            command: TenMinuteM0Lead5mOosCommand::Status {
                output_dir,
                watch: true,
                interval_ms: 750,
            }
        } if output_dir == PathBuf::from("artifacts/lead-future")
    ));
}

#[test]
fn parse_ten_minute_m0_train_with_lead5m_research_artifacts() {
    let cli = Cli::try_parse_from([
        "trading_system",
        "ten-minute-m0-train",
        "--config",
        "config.yaml",
        "--dataset-dir",
        "artifacts/ten_minute_m0/core-v1",
        "--lead5m-dataset-dir",
        "artifacts/ten_minute_m0/lead5m/lead-v1",
        "--lead5m-model",
        "artifacts/models/lead5m.json",
        "--lead5m-audit",
        "artifacts/models/lead5m-audit.json",
    ])
    .expect("Lead5m research training options");

    assert!(matches!(
        cli.command,
        Command::TenMinuteM0Train {
            dataset_dir: Some(dataset_dir),
            lead5m_dataset_dir: Some(lead5m_dataset_dir),
            lead5m_model: Some(lead5m_model),
            lead5m_audit: Some(lead5m_audit),
            ..
        } if dataset_dir == PathBuf::from("artifacts/ten_minute_m0/core-v1")
            && lead5m_dataset_dir == PathBuf::from("artifacts/ten_minute_m0/lead5m/lead-v1")
            && lead5m_model == PathBuf::from("artifacts/models/lead5m.json")
            && lead5m_audit == PathBuf::from("artifacts/models/lead5m-audit.json")
    ));
}

#[test]
fn lead5m_training_cli_requires_the_complete_research_artifact_set() {
    assert!(
        Cli::try_parse_from([
            "trading_system",
            "ten-minute-m0-train",
            "--dataset-dir",
            "artifacts/ten_minute_m0/core-v1",
            "--lead5m-dataset-dir",
            "artifacts/ten_minute_m0/lead5m/lead-v1",
        ])
        .is_err()
    );
}

#[test]
fn poly_two_leg_report_accepts_validation_options() {
    let cli = Cli::try_parse_from([
        "trading_system",
        "poly-two-leg-report",
        "--path",
        "logs/poly_two_leg_markouts_v2.csv",
        "--train-fraction",
        "0.7",
        "--ece-bins",
        "12",
        "--bootstrap-iterations",
        "3000",
        "--output-json",
        "artifacts/poly_two_leg_report.json.gz",
    ])
    .expect("poly-two-leg-report should accept validation options");

    assert!(matches!(
        cli.command,
        Command::PolyTwoLegReport {
            path: Some(path),
            train_fraction,
            ece_bins: 12,
            bootstrap_iterations: 3_000,
            output_json: Some(output_json),
            ..
        } if path == PathBuf::from("logs/poly_two_leg_markouts_v2.csv")
            && train_fraction == 0.7
            && output_json == PathBuf::from("artifacts/poly_two_leg_report.json.gz")
    ));
}

#[test]
fn cross_market_fusion_update_accepts_frozen_window_options() {
    let cli = Cli::try_parse_from([
        "trading_system",
        "cross-market-fusion-update",
        "--path",
        "logs/poly_two_leg_markouts_v2.csv",
        "--dataset",
        "future-validation",
        "--window-id",
        "1783643820_1783651020",
        "--window-start-ms",
        "1783643820000",
        "--window-end-ms",
        "1783651020000",
        "--finalized-at-ms",
        "1783651620000",
        "--state-path",
        "logs/cross_market_fusion_state_v2.json",
        "--output-json",
        "artifacts/cross_market_fusion_window.json",
    ])
    .expect("cross-market-fusion-update should accept finalized windows");

    assert!(matches!(
        cli.command,
        Command::CrossMarketFusionUpdate {
            path: Some(path),
            dataset: FusionDatasetArg::FutureValidation,
            window_id,
            window_start_ms: 1_783_643_820_000,
            window_end_ms: 1_783_651_020_000,
            finalized_at_ms: 1_783_651_620_000,
            state_path: Some(state_path),
            output_json: Some(output_json),
            ..
        } if path == PathBuf::from("logs/poly_two_leg_markouts_v2.csv")
            && window_id == "1783643820_1783651020"
            && state_path == PathBuf::from("logs/cross_market_fusion_state_v2.json")
            && output_json == PathBuf::from("artifacts/cross_market_fusion_window.json")
    ));
}

#[test]
fn ten_minute_candidate_update_accepts_frozen_window_options() {
    let cli = Cli::try_parse_from([
        "trading_system",
        "ten-minute-candidate-update",
        "--path",
        "logs/ten_minute_pricing_markouts_v2.csv",
        "--window-id",
        "1783643820_1783651020",
        "--window-start-ms",
        "1783643820000",
        "--window-end-ms",
        "1783651020000",
        "--finalized-at-ms",
        "1783651620000",
        "--state-path",
        "logs/ten_minute_candidate_validation_v4.json",
        "--output-json",
        "artifacts/research_runs/ten_minute_candidates/window.json",
    ])
    .expect("ten-minute-candidate-update should accept finalized window options");

    assert!(matches!(
        cli.command,
        Command::TenMinuteCandidateUpdate {
            path: Some(path),
            window_id,
            window_start_ms: 1_783_643_820_000,
            window_end_ms: 1_783_651_020_000,
            finalized_at_ms: 1_783_651_620_000,
            state_path: Some(state_path),
            output_json: Some(output_json),
            ..
        } if path == PathBuf::from("logs/ten_minute_pricing_markouts_v2.csv")
            && window_id == "1783643820_1783651020"
            && state_path == PathBuf::from("logs/ten_minute_candidate_validation_v4.json")
            && output_json == PathBuf::from(
                "artifacts/research_runs/ten_minute_candidates/window.json"
            )
    ));
}

#[test]
fn alpha_context_edge_accepts_realtime_context_options() {
    let cli = Cli::try_parse_from([
        "trading_system",
        "alpha-context-edge",
        "--path",
        "logs/alpha_context_markouts_v4.csv",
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
        } if path == PathBuf::from("logs/alpha_context_markouts_v4.csv")
    ));
}

#[test]
fn alpha_context_edge_accepts_exact_window_finalization() {
    let cli = Cli::try_parse_from([
        "trading_system",
        "alpha-context-edge",
        "--window-start-ms",
        "1785464400000",
        "--window-end-ms",
        "1785471600000",
        "--generation-id",
        "20260731T012000Z",
        "--finalized-at-ms",
        "1785472200000",
        "--skip-empty-output",
    ])
    .expect("alpha-context-edge should accept exact finalized window metadata");

    assert!(matches!(
        cli.command,
        Command::AlphaContextEdge {
            window_start_ms: Some(1785464400000),
            window_end_ms: Some(1785471600000),
            generation_id: Some(generation_id),
            finalized_at_ms: Some(1785472200000),
            skip_empty_output: true,
            ..
        } if generation_id == "20260731T012000Z"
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
        "--output",
        "artifacts/risk_reports/2026-08-07.txt",
    ])
    .expect("risk-report should accept paper source");

    assert!(matches!(
        cli.command,
        Command::RiskReport {
            source,
            path,
            output,
            ..
        } if source == "paper"
            && path == Some(PathBuf::from("logs/alpha_paper_settlements.csv"))
            && output == Some(PathBuf::from("artifacts/risk_reports/2026-08-07.txt"))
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
fn daily_report_accepts_legacy_pending_override_and_artifact_paths() {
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
