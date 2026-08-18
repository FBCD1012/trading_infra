#[path = "main/cli.rs"]
mod cli;
#[path = "main/dispatch.rs"]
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
    std::process::Command::new(research)
        .args(arguments.iter().skip(1))
        .status()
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
use dispatch::runtime_dispatch::validate_liquidity_output_mode;
#[cfg(test)]
use dispatch::{load_required_config, research_paths_refer_same_location};

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let arguments = std::env::args_os().collect::<Vec<_>>();
    if arguments.get(1).is_some_and(|command| {
        ownership::command_owner(command) == ownership::CommandOwner::Research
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
