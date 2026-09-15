use clap::{Parser, Subcommand, ValueEnum};
use std::{net::SocketAddr, path::PathBuf};
use trading_core::backtest_protocol::BacktestEntryMode;

mod subcommands;
pub use subcommands::*;

#[derive(Debug, Parser)]
#[command(name = "trading_system")]
pub struct Cli {
    #[command(subcommand)]
    pub command: Command,
}

#[derive(Debug, Subcommand)]
pub enum Command {
    CrowdEntryForecast {
        #[arg(long, default_value = "config.yaml")]
        config: String,
        #[arg(long, default_value = "http://127.0.0.1:8787/v1/liquidity/snapshot")]
        liquidity_url: String,
        #[arg(long, default_value = "logs/crowd_entry_forecast")]
        output_dir: PathBuf,
    },
    CrowdEntryJointPath {
        #[command(subcommand)]
        command: CrowdEntryJointPathCommand,
    },
    ArchiveGeneration {
        #[command(subcommand)]
        command: ArchiveGenerationCommand,
    },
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
    TenMinutePricingSource {
        #[arg(long, default_value = "config.yaml")]
        config: String,
        #[arg(long, default_value = "http://127.0.0.1:8787/v1/liquidity/snapshot")]
        liquidity_url: String,
        #[arg(
            long,
            default_value = "logs/ten_minute_pricing_source_settlement.sqlite3"
        )]
        database: PathBuf,
        #[arg(long, default_value_t = 500)]
        interval_ms: u64,
        #[arg(long, default_value_t = 3_000)]
        stale_after_ms: i64,
        #[arg(long)]
        once: bool,
    },
    PolymarketProbability {
        #[arg(long, default_value = "config.yaml")]
        config: String,
        #[arg(long = "asset-id")]
        asset_ids: Vec<String>,
        #[arg(long)]
        output: Option<PathBuf>,
    },
    CrossMarketProbabilityReport {
        #[arg(long, default_value = "config.yaml")]
        config: String,
        #[arg(long)]
        path: Option<PathBuf>,
    },
    TenMinutePricingReport {
        #[arg(long, default_value = "config.yaml")]
        config: String,
        #[arg(long)]
        path: Option<PathBuf>,
        #[arg(long, default_value_t = 0.7)]
        train_fraction: f64,
        #[arg(long, default_value_t = 10)]
        ece_bins: usize,
        #[arg(long, default_value_t = 2_000)]
        bootstrap_iterations: usize,
        #[arg(long)]
        output_json: Option<PathBuf>,
    },
    TenMinuteM2 {
        #[command(subcommand)]
        command: TenMinuteM2Command,
    },
    TenMinuteM4 {
        #[command(subcommand)]
        command: TenMinuteM4Command,
    },
    TenMinutePathRisk {
        #[command(subcommand)]
        command: TenMinutePathRiskCommand,
    },
    TenMinuteM0Train {
        #[arg(long, default_value = "config.yaml")]
        config: String,
        #[arg(long, conflicts_with = "dataset_dir")]
        path: Option<PathBuf>,
        #[arg(long, conflicts_with = "path")]
        dataset_dir: Option<PathBuf>,
        #[arg(long)]
        internal_model: Option<PathBuf>,
        #[arg(long)]
        poly_model: Option<PathBuf>,
        #[arg(long)]
        validation_state: Option<PathBuf>,
        #[arg(
            long,
            requires_all = ["dataset_dir", "lead5m_model", "lead5m_audit"]
        )]
        lead5m_dataset_dir: Option<PathBuf>,
        #[arg(long, requires = "lead5m_dataset_dir")]
        lead5m_model: Option<PathBuf>,
        #[arg(long, requires = "lead5m_dataset_dir")]
        lead5m_audit: Option<PathBuf>,
    },
    TenMinuteM0BuildDataset {
        #[arg(long, default_value = "config.yaml")]
        config: String,
        #[arg(long)]
        settlement_db: Option<PathBuf>,
        #[arg(long)]
        markouts: Option<PathBuf>,
        #[arg(long)]
        microstructure_samples: Option<PathBuf>,
        #[arg(long)]
        depth_behavior: Option<PathBuf>,
        #[arg(long)]
        depth_delta: Option<PathBuf>,
        #[arg(long)]
        depth_compact_root: Option<PathBuf>,
        #[arg(long)]
        output_dir: Option<PathBuf>,
        #[arg(long)]
        dataset_id: Option<String>,
        #[arg(long)]
        cutoff_ms: Option<i64>,
    },
    TenMinuteM0BuildLead5mDataset {
        #[arg(long)]
        core_dataset_dir: PathBuf,
        #[arg(long)]
        poly_markouts: PathBuf,
        #[arg(long)]
        output_dir: PathBuf,
        #[arg(long)]
        dataset_id: String,
        #[arg(long, default_value_t = 10_000)]
        max_capture_delay_ms: i64,
        #[arg(long, default_value_t = 2_000)]
        max_quote_age_ms: i64,
    },
    TenMinuteM0Lead5mOos {
        #[command(subcommand)]
        command: TenMinuteM0Lead5mOosCommand,
    },
    TenMinuteM0Probability {
        #[arg(long, default_value = "config.yaml")]
        config: String,
        #[arg(long)]
        once: bool,
        #[arg(long, default_value_t = 1_000)]
        interval_ms: u64,
    },
    PolyTwoLegReport {
        #[arg(long, default_value = "config.yaml")]
        config: String,
        #[arg(long)]
        path: Option<PathBuf>,
        #[arg(long, default_value_t = 0.7)]
        train_fraction: f64,
        #[arg(long, default_value_t = 10)]
        ece_bins: usize,
        #[arg(long, default_value_t = 2_000)]
        bootstrap_iterations: usize,
        #[arg(long)]
        output_json: Option<PathBuf>,
    },
    CrossMarketFusionUpdate {
        #[arg(long, default_value = "config.yaml")]
        config: String,
        #[arg(long)]
        path: Option<PathBuf>,
        #[arg(long, value_enum)]
        dataset: FusionDatasetArg,
        #[arg(long)]
        window_id: String,
        #[arg(long)]
        window_start_ms: i64,
        #[arg(long)]
        window_end_ms: i64,
        #[arg(long)]
        finalized_at_ms: i64,
        #[arg(long)]
        state_path: Option<PathBuf>,
        #[arg(long)]
        output_json: Option<PathBuf>,
    },
    TenMinuteCandidateUpdate {
        #[arg(long, default_value = "config.yaml")]
        config: String,
        #[arg(long)]
        path: Option<PathBuf>,
        #[arg(long)]
        window_id: String,
        #[arg(long)]
        window_start_ms: i64,
        #[arg(long)]
        window_end_ms: i64,
        #[arg(long)]
        finalized_at_ms: i64,
        #[arg(long)]
        state_path: Option<PathBuf>,
        #[arg(long)]
        output_json: Option<PathBuf>,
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
        min_samples: usize,
        #[arg(long, default_value_t = 0.56)]
        min_win_rate: f64,
    },
    Ruleset {
        #[command(subcommand)]
        command: RulesetCommand,
    },
    RiskReport {
        #[arg(long, default_value = "paper")]
        source: String,
        #[arg(long)]
        path: Option<PathBuf>,
        #[arg(long)]
        output: Option<PathBuf>,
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
    SettlementTrace {
        #[arg(long)]
        id: String,
        #[arg(long, default_value = "config.yaml")]
        config: String,
        #[arg(long)]
        database: Option<PathBuf>,
        #[arg(long)]
        json: bool,
    },
    SettlementCheck {
        #[arg(long, default_value = "config.yaml")]
        config: String,
        #[arg(long)]
        database: Option<PathBuf>,
        #[arg(long)]
        json: bool,
    },
    /// Offline Settlement retention/index maintenance. Stop live services first.
    SettlementMaintain {
        #[arg(long, default_value = "config.yaml")]
        config: String,
        #[arg(long)]
        database: Option<PathBuf>,
        #[arg(long, default_value_t = 7)]
        retention_days: u64,
        #[arg(long, default_value_t = 1_000)]
        batch_size: u64,
        #[arg(long)]
        compact: bool,
    },
    Trace {
        #[command(subcommand)]
        command: TraceCommand,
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
        #[arg(long)]
        research_action: Option<String>,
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
    MicrostructureAsofReversal {
        #[arg(long, default_value = "config.yaml")]
        config: String,
        #[arg(long)]
        path: Option<PathBuf>,
        #[arg(long, default_value = "30,60,180,600")]
        horizons_sec: String,
        #[arg(long, default_value_t = 20)]
        min_samples: usize,
        #[arg(long, default_value_t = 20)]
        min_baseline_samples: usize,
        #[arg(long, default_value_t = 15)]
        cluster_gap_sec: u64,
        #[arg(long, default_value_t = 72)]
        history_hours: u64,
        #[arg(long)]
        window_start_ms: Option<i64>,
        #[arg(long)]
        window_end_ms: Option<i64>,
        #[arg(long, default_value_t = 5_000)]
        max_markout_lag_ms: i64,
        #[arg(long)]
        include_low_quality: bool,
        #[arg(long)]
        output_json: Option<PathBuf>,
    },
    MicrostructureFreezeUpdate {
        #[arg(long, default_value = "config.yaml")]
        config: String,
        #[arg(long)]
        path: Option<PathBuf>,
        #[arg(long)]
        window_id: String,
        #[arg(long)]
        window_start_ms: i64,
        #[arg(long)]
        window_end_ms: i64,
        #[arg(long, default_value_t = 600)]
        settlement_delay_sec: u64,
        #[arg(long)]
        finalized_at_ms: i64,
        #[arg(long, default_value_t = 15)]
        cluster_gap_sec: u64,
        #[arg(long)]
        include_low_quality: bool,
        #[arg(long)]
        state_path: Option<PathBuf>,
        #[arg(long)]
        output_json: Option<PathBuf>,
    },
    AlphaContextEdge {
        #[arg(long, default_value = "config.yaml")]
        config: String,
        #[arg(long)]
        path: Option<PathBuf>,
        #[arg(long, default_value_t = 600)]
        cluster_gap_sec: u64,
        #[arg(long, default_value_t = 10)]
        min_samples: usize,
        #[arg(long, default_value_t = 30)]
        top: usize,
        #[arg(long)]
        recent_hours: Option<u64>,
        #[arg(long)]
        window_start_ms: Option<i64>,
        #[arg(long)]
        window_end_ms: Option<i64>,
        #[arg(long)]
        generation_id: Option<String>,
        #[arg(long)]
        finalized_at_ms: Option<i64>,
        #[arg(long)]
        selected_only: bool,
        #[arg(long)]
        execution_allowed_only: bool,
        #[arg(long)]
        skip_empty_output: bool,
        #[arg(long)]
        output_json: Option<PathBuf>,
    },
}

#[derive(Debug, Subcommand)]
pub enum TraceCommand {
    Status {
        #[arg(long, default_value = "logs/observability")]
        directory: PathBuf,
        #[arg(long)]
        session: Option<String>,
        #[arg(long)]
        json: bool,
    },
    Follow {
        #[arg(long, default_value = "logs/observability")]
        directory: PathBuf,
        #[arg(long)]
        session: Option<String>,
    },
    Query {
        #[arg(long, default_value = "logs/observability")]
        directory: PathBuf,
        #[arg(long)]
        session: Option<String>,
        #[arg(long)]
        run: Option<String>,
        #[arg(long)]
        module: Option<String>,
        #[arg(long)]
        window: Option<String>,
        #[arg(long)]
        event: Option<String>,
        #[arg(long)]
        event_code: Option<String>,
        #[arg(long)]
        since: Option<String>,
        #[arg(long)]
        until: Option<String>,
        #[arg(long, default_value_t = 10_000)]
        limit: usize,
        #[arg(long)]
        json: bool,
    },
    Doctor {
        #[arg(long, default_value = "logs/observability")]
        directory: PathBuf,
        #[arg(long)]
        json: bool,
    },
}

#[cfg(test)]
mod reconstructed_path_command_tests {
    use super::*;

    #[test]
    fn reconstructed_path_pretraining_command_parses_isolated_paths_and_policy() {
        let cli = Cli::try_parse_from([
            "trading_research",
            "ten-minute-path-risk",
            "pretrain-reconstructed",
            "--dataset",
            "path.json.gz",
            "--output-dir",
            "isolated-output",
            "--min-windows-per-phase",
            "2000",
            "--optimization-iterations",
            "600",
            "--embargo-windows",
            "6",
        ])
        .expect("parse reconstructed path command");

        let Command::TenMinutePathRisk {
            command:
                TenMinutePathRiskCommand::PretrainReconstructed {
                    dataset,
                    output_dir,
                    min_windows_per_phase,
                    optimization_iterations,
                    embargo_windows,
                },
        } = cli.command
        else {
            panic!("unexpected command")
        };
        assert_eq!(dataset, PathBuf::from("path.json.gz"));
        assert_eq!(output_dir, PathBuf::from("isolated-output"));
        assert_eq!(min_windows_per_phase, 2_000);
        assert_eq!(optimization_iterations, 600);
        assert_eq!(embargo_windows, 6);
    }

    #[test]
    fn v2_volatility_pretraining_command_parses_isolated_inputs_and_fit_policy() {
        let cli = Cli::try_parse_from([
            "trading_research",
            "ten-minute-path-risk",
            "pretrain-v2-volatility",
            "--dataset",
            "path-v2.json.gz",
            "--manifest",
            "manifest-v2.json",
            "--v1-artifact",
            "path-risk-v1.json",
            "--output-dir",
            "isolated-v2-output",
            "--scale-iterations",
            "1200",
            "--quantile-iterations",
            "60",
            "--embargo-windows",
            "6",
            "--minimum-leaf-rows",
            "32",
        ])
        .expect("parse V2 volatility pretraining command");

        let Command::TenMinutePathRisk {
            command:
                TenMinutePathRiskCommand::PretrainV2Volatility {
                    dataset,
                    manifest,
                    v1_artifact,
                    output_dir,
                    scale_iterations,
                    quantile_iterations,
                    embargo_windows,
                    minimum_leaf_rows,
                },
        } = cli.command
        else {
            panic!("unexpected command")
        };
        assert_eq!(dataset, PathBuf::from("path-v2.json.gz"));
        assert_eq!(manifest, PathBuf::from("manifest-v2.json"));
        assert_eq!(v1_artifact, PathBuf::from("path-risk-v1.json"));
        assert_eq!(output_dir, PathBuf::from("isolated-v2-output"));
        assert_eq!(scale_iterations, 1_200);
        assert_eq!(quantile_iterations, 60);
        assert_eq!(embargo_windows, 6);
        assert_eq!(minimum_leaf_rows, 32);
    }
}
