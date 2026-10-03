use anyhow::Result;
use clap::Parser;
use std::path::PathBuf;
use trading_infra::observability::{
    HealthState, ModuleDescriptor, ModuleKind, ObservabilityLayer, init_process_observability,
};

#[derive(Parser)]
struct Args {
    #[arg(long)]
    root: PathBuf,
    #[arg(long)]
    frozen_joint: PathBuf,
    #[arg(long)]
    output: PathBuf,
}
fn main() -> Result<()> {
    let args = Args::parse();
    let guard = init_process_observability("audit-joint-microstructure-sources")?;
    let module = guard.module(ModuleDescriptor::new(
        "joint-microstructure-source-ledger",
        ObservabilityLayer::Research,
        "v1",
        ModuleKind::ResearchTask,
    ));
    module.started();
    let result = trading_research::joint_microstructure_rebuild::inventory::run(
        &args.root,
        &args.frozen_joint,
        &args.output,
    );
    match &result {
        Ok(()) => module.health(
            HealthState::Healthy,
            "source inventory complete; not a training dataset",
        ),
        Err(e) => module.health(HealthState::Unavailable, format!("{e:#}")),
    };
    module.stopped();
    result
}
