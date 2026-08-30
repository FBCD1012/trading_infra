use std::{net::SocketAddr, path::PathBuf};

use clap::{Parser, Subcommand, ValueEnum};

#[derive(Debug, Parser)]
#[command(name = "trading_system")]
pub(super) struct Cli {
    #[command(subcommand)]
    pub(super) command: Command,
}

#[derive(Debug, Subcommand)]
pub(super) enum Command {
    CrowdEntryForecast {
        #[arg(long, default_value = "config.yaml")]
        config: String,
        #[arg(long, default_value = "http://127.0.0.1:8787/v1/liquidity/snapshot")]
        liquidity_url: String,
        #[arg(long, default_value = "logs/crowd_entry_forecast")]
        output_dir: PathBuf,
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
    TenMinuteM0Probability {
        #[arg(long, default_value = "config.yaml")]
        config: String,
        #[arg(long)]
        once: bool,
        #[arg(long, default_value_t = 1_000)]
        interval_ms: u64,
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
}

#[derive(Debug, Subcommand)]
pub(super) enum ArchiveGenerationCommand {
    Plan {
        #[arg(long, default_value = ".")]
        root: PathBuf,
        #[arg(long, default_value = "config.yaml")]
        config: PathBuf,
        #[arg(long, default_value = "artifacts/runtime_resets/fresh_research")]
        archive_root: PathBuf,
        #[arg(long)]
        run_id: Option<String>,
    },
    Run {
        #[arg(long, default_value = ".")]
        root: PathBuf,
        #[arg(long, default_value = "config.yaml")]
        config: PathBuf,
        #[arg(long, default_value = "artifacts/runtime_resets/fresh_research")]
        archive_root: PathBuf,
        #[arg(long)]
        run_id: Option<String>,
        #[arg(long)]
        start_after: bool,
    },
    Verify {
        #[arg(long)]
        archive: PathBuf,
    },
}

#[derive(Debug, Clone, Copy, ValueEnum, PartialEq, Eq)]
pub(super) enum LiquidityOutputMode {
    Text,
    Json,
    JsonStream,
    LatencyJsonStream,
}
