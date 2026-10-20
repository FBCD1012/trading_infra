use anyhow::Result;
use clap::Parser;
use std::path::PathBuf;
use trading_infra::observability::{
    HealthState, ModuleDescriptor, ModuleKind, ObservabilityLayer, init_process_observability,
};
#[derive(Parser)]
struct Args {
    #[arg(long)]
    observations: PathBuf,
    #[arg(long)]
    tape_closed: PathBuf,
    #[arg(long)]
    frozen_base: PathBuf,
    #[arg(long)]
    output: PathBuf,
}
fn main() -> Result<()> {
    let a = Args::parse();
    let guard = init_process_observability("build-microstructure-joint")?;
    let module = guard.module(ModuleDescriptor::new(
        "build-microstructure-joint",
        ObservabilityLayer::Research,
        "microstructure_joint_dataset.v1",
        ModuleKind::ResearchTask,
    ));
    module.started();
    let result = trading_research::microstructure_joint_data::build(
        &a.observations,
        &a.tape_closed,
        &a.frozen_base,
        &a.output,
    );
    match &result {
        Ok(()) => module.health(HealthState::Healthy, "joint reconstruction complete"),
        Err(e) => module.health(HealthState::Unavailable, format!("{e:#}")),
    };
    module.stopped();
    result
}
