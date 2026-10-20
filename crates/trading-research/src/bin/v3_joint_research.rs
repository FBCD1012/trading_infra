use anyhow::Result;
use clap::{Parser, Subcommand};
use std::path::PathBuf;
use trading_infra::observability::{
    HealthState, ModuleDescriptor, ModuleKind, ObservabilityLayer, init_process_observability,
};
#[derive(Parser)]
struct Args {
    #[command(subcommand)]
    command: Command,
}
#[derive(Subcommand)]
enum Command {
    Train {
        #[arg(long)]
        dataset: PathBuf,
        #[arg(long)]
        output: PathBuf,
    },
    Build {
        #[arg(long)]
        trade_closed: PathBuf,
        #[arg(long)]
        wall_directory: PathBuf,
        #[arg(long)]
        frozen_base: PathBuf,
        #[arg(long)]
        output: PathBuf,
    },
}
fn main() -> Result<()> {
    let args = Args::parse();
    let guard = init_process_observability("v3-joint-research")?;
    let module = guard.module(ModuleDescriptor::new(
        "v3-joint-research",
        ObservabilityLayer::Research,
        trading_research::v3_joint_dataset::DATASET_PROTOCOL,
        ModuleKind::ResearchTask,
    ));
    module.started();
    let result = match args.command {
        Command::Train { dataset, output } => {
            trading_research::v3_joint_training::train(&dataset, &output)
        }
        Command::Build {
            trade_closed,
            wall_directory,
            frozen_base,
            output,
        } => trading_research::v3_joint_dataset::build(
            &trade_closed,
            &wall_directory,
            &frozen_base,
            &output,
        ),
    };
    match &result {
        Ok(()) => module.health(
            HealthState::Healthy,
            "research artifact complete; not Future OOS",
        ),
        Err(e) => module.health(HealthState::Unavailable, format!("{e:#}")),
    };
    module.stopped();
    result
}
