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

fn forward_to_research(
    arguments: &[std::ffi::OsString],
) -> std::io::Result<std::process::ExitStatus> {
    let current = std::env::current_exe()?;
    let extension = current.extension().map(std::ffi::OsStr::to_owned);
    let mut research = current;
    research.set_file_name("trading_research");
    if let Some(extension) = extension {
        research.set_extension(extension);
    }
    let mut command = std::process::Command::new(research);
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        if let Some(program_name) = arguments.first() {
            command.arg0(program_name);
        }
    }
    command.args(arguments.iter().skip(1)).status()
}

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
    if arguments.get(1).is_some_and(|command| {
        ownership::command_owner(command) == ownership::CommandOwner::Research
            || matches!(command.to_str(), Some("--help" | "-h" | "help"))
    }) {
        let status = forward_to_research(&arguments)?;
        std::process::exit(status.code().unwrap_or(1));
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
