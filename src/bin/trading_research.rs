#[path = "../main/dispatch.rs"]
mod dispatch;
#[path = "../main/ownership.rs"]
mod ownership;

use clap::{CommandFactory, FromArgMatches};
use trading_infra::observability::{
    HealthState, ModuleDescriptor, ModuleKind, ObservabilityLayer, init_process_observability,
};
use trading_research::command_cli::Cli;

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
        matches!(
            ownership::command_owner(command),
            ownership::CommandOwner::Runtime | ownership::CommandOwner::Operations
        )
    }) {
        eprintln!("error: runtime-only command; use trading_system");
        std::process::exit(2);
    }

    // The shared legacy enum remains readable for compatibility tests, but
    // executable help and parsing expose only research-owned commands.
    let schema = Cli::command();
    let commands = schema
        .get_subcommands()
        .filter(|command| {
            !matches!(
                ownership::command_owner(std::ffi::OsStr::new(command.get_name())),
                ownership::CommandOwner::Runtime | ownership::CommandOwner::Operations
            )
        })
        .cloned();
    let matches = clap::Command::new("trading_research")
        .subcommand_required(true)
        .arg_required_else_help(true)
        .subcommands(commands)
        .get_matches_from(arguments);
    let cli = Cli::from_arg_matches(&matches).unwrap_or_else(|error| error.exit());
    let observability = init_process_observability("trading-research")?;
    let research_module = observability.module(ModuleDescriptor::new(
        "research-cli",
        ObservabilityLayer::Research,
        env!("CARGO_PKG_VERSION"),
        ModuleKind::ResearchTask,
    ));
    research_module.health(HealthState::Healthy, "research command router ready");
    dispatch::dispatch(cli.command).await
}
