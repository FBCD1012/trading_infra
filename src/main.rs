#[path = "main/cli.rs"]
mod cli;
#[path = "main/dispatch.rs"]
mod dispatch;

use clap::Parser;
use cli::Cli;
use tracing_subscriber::{EnvFilter, fmt::format::FmtSpan};

#[cfg(test)]
use cli::{
    Command, EntryModeArg, GovernanceCommand, LiquidityOutputMode, ReplayCommand, RulesetCommand,
    RulesetValidationMode, SloCommand,
};
#[cfg(test)]
use dispatch::{load_required_config, validate_liquidity_output_mode};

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
