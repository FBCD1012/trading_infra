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
    FreezeWall {
        #[arg(long)]
        input: PathBuf,
        #[arg(long)]
        experts: PathBuf,
        #[arg(long)]
        frozen_joint: PathBuf,
        #[arg(long)]
        output: PathBuf,
    },
    WallGated {
        #[arg(long)]
        input: PathBuf,
        #[arg(long)]
        observations: PathBuf,
        #[arg(long)]
        experts: PathBuf,
        #[arg(long)]
        output: PathBuf,
    },
    CrossDate {
        #[arg(long)]
        input: PathBuf,
        #[arg(long)]
        frozen_joint: PathBuf,
        #[arg(long)]
        output: PathBuf,
    },
    Build {
        #[arg(long)]
        observations: PathBuf,
        #[arg(long)]
        rejections: PathBuf,
        #[arg(long)]
        replay: Vec<PathBuf>,
        #[arg(long)]
        frozen_joint: PathBuf,
        #[arg(long)]
        output: PathBuf,
    },
    Train {
        #[arg(long)]
        input: PathBuf,
        #[arg(long)]
        frozen_joint: PathBuf,
        #[arg(long)]
        output: PathBuf,
    },
}
fn main() -> Result<()> {
    let a = Args::parse();
    let guard = init_process_observability("joint-microstructure-rebuild")?;
    let module = guard.module(ModuleDescriptor::new(
        "joint-microstructure-rebuild",
        ObservabilityLayer::Research,
        "v1",
        ModuleKind::ResearchTask,
    ));
    let result = match a.command {
        Command::FreezeWall {
            input,
            experts,
            frozen_joint,
            output,
        } => trading_research::joint_microstructure_rebuild::frozen_wall::freeze(
            &input,
            &experts,
            &frozen_joint,
            &output,
        ),
        Command::WallGated {
            input,
            observations,
            experts,
            output,
        } => trading_research::joint_microstructure_rebuild::wall_gate::evaluate(
            &input,
            &observations,
            &experts,
            &output,
        ),
        Command::CrossDate {
            input,
            frozen_joint,
            output,
        } => trading_research::joint_microstructure_rebuild::cross_date::run(
            &input,
            &frozen_joint,
            &output,
        ),
        Command::Build {
            observations,
            rejections,
            replay,
            frozen_joint,
            output,
        } => trading_research::joint_microstructure_rebuild::hybrid::build(
            &observations,
            &rejections,
            &replay,
            &frozen_joint,
            &output,
        ),
        Command::Train {
            input,
            frozen_joint,
            output,
        } => trading_research::joint_microstructure_rebuild::runner::train(
            &input,
            &frozen_joint,
            &output,
        ),
    };
    match &result {
        Ok(()) => module.health(HealthState::Healthy, "research batch complete"),
        Err(e) => module.health(HealthState::Unavailable, format!("{e:#}")),
    };
    result
}
