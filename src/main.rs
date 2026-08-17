#[path = "main/cli.rs"]
mod cli;
#[path = "main/dispatch.rs"]
mod dispatch;

use clap::Parser;
use cli::Cli;
use tracing_subscriber::{EnvFilter, fmt::format::FmtSpan};

#[cfg(test)]
use cli::{
    ArchiveGenerationCommand, Command, CrowdEntryJointPathCommand, EntryModeArg, FusionDatasetArg,
    GovernanceCommand, LiquidityOutputMode, ReplayCommand, RulesetCommand, SloCommand,
    TenMinuteM0Lead5mOosCommand, TenMinuteM2Command, TenMinuteM2OosCommand,
    TenMinuteM2ShadowCommand, TenMinuteM3V3Command, TenMinuteM4Command,
    TenMinuteM4OosCommand, TenMinutePathRiskCommand, TenMinutePathRiskOosCommand,
};
#[cfg(test)]
use dispatch::{
    load_required_config, research_paths_refer_same_location, validate_liquidity_output_mode,
};

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info")),
        )
        .with_span_events(FmtSpan::CLOSE)
        .init();

    let cli = Cli::parse();
    dispatch::dispatch(cli.command).await
}

#[cfg(test)]
#[path = "main/tests.rs"]
mod tests;
