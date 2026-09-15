#[cfg(not(test))]
#[path = "main/runtime_cli.rs"]
mod cli;
#[cfg(test)]
mod cli {
    pub use trading_research::command_cli::*;
}
#[path = "main/runtime_router.rs"]
mod dispatch;
#[path = "main/ownership.rs"]
mod ownership;

use clap::Parser;
use cli::Cli;
use tracing_subscriber::{EnvFilter, fmt::format::FmtSpan};

#[cfg(test)]
use cli::{
    ArchiveGenerationCommand, Command, CrowdEntryJointPathCommand, EntryModeArg, FusionDatasetArg,
    GovernanceCommand, LiquidityOutputMode, ReplayCommand, RulesetCommand, SloCommand,
    TenMinuteM0Lead5mOosCommand, TenMinuteM2Command, TenMinuteM2OosCommand,
    TenMinuteM2ShadowCommand, TenMinuteM3V3Command, TenMinuteM4Command, TenMinuteM4OosCommand,
    TenMinutePathRiskCommand, TenMinutePathRiskOosCommand,
};
#[cfg(test)]
use dispatch::load_required_config;
#[cfg(test)]
use dispatch::runtime_dispatch::validate_liquidity_output_mode;

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    if let Some(root) = std::env::var_os("TRADING_RUNTIME_ROOT") {
        std::env::set_current_dir(&root).map_err(|error| {
            anyhow::anyhow!(
                "failed to enter TRADING_RUNTIME_ROOT {}: {error}",
                std::path::Path::new(&root).display()
            )
        })?;
    }
    let arguments = std::env::args_os().collect::<Vec<_>>();
    let command = arguments.get(
        if arguments.get(1).and_then(|arg| arg.to_str()) == Some("help") {
            2
        } else {
            1
        },
    );
    if let Some(command) = command
        .filter(|command| ownership::command_owner(command) == ownership::CommandOwner::Research)
    {
        eprintln!(
            "error: research command forwarding has been retired. Use trading_research {} with the same arguments (use --help for command help).\n构建研究入口：cargo build --release --bin trading_research --features research-cli",
            command.to_string_lossy()
        );
        std::process::exit(2);
    }

    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info")),
        )
        .with_span_events(FmtSpan::CLOSE)
        .init();

    let cli = Cli::parse_from(arguments);
    dispatch::dispatch(cli.command).await
}

#[cfg(test)]
#[path = "main/tests.rs"]
mod tests;
