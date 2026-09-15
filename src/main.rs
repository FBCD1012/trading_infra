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
use cli::{Cli, Command};
use trading_infra::observability::{
    HealthState, ModuleDescriptor, ModuleKind, ObservabilityLayer, init_process_observability,
};

#[cfg(test)]
use cli::{
    ArchiveGenerationCommand, CrowdEntryJointPathCommand, EntryModeArg, FusionDatasetArg,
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

    let cli = Cli::parse_from(arguments);
    let observability = if matches!(&cli.command, Command::Trace { .. }) {
        None
    } else {
        Some(init_process_observability("trading-system")?)
    };
    let runtime_module = observability.as_ref().map(|observability| {
        let descriptor = if matches!(
            &cli.command,
            Command::Liquidity { .. } | Command::LiquidityServe { .. }
        ) {
            ModuleDescriptor::new(
                "liquidity-engine",
                ObservabilityLayer::Compute,
                env!("CARGO_PKG_VERSION"),
                ModuleKind::Calculator,
            )
        } else {
            ModuleDescriptor::new(
                "runtime",
                ObservabilityLayer::Runtime,
                env!("CARGO_PKG_VERSION"),
                ModuleKind::Runtime,
            )
        };
        let module = observability.module(descriptor);
        module.health(HealthState::Healthy, "runtime command router ready");
        module
    });

    let result = dispatch::dispatch(cli.command).await;
    drop(runtime_module);
    drop(observability);
    result
}

#[cfg(test)]
#[path = "main/tests.rs"]
mod tests;
