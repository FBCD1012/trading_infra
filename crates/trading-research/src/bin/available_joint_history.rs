use anyhow::Result;
use clap::Parser;
use std::path::PathBuf;
use trading_infra::observability::{
    HealthState, ModuleDescriptor, ModuleKind, ObservabilityLayer, init_process_observability,
};

#[derive(Parser)]
struct Args {
    #[arg(long)]
    history: PathBuf,
    #[arg(long)]
    raw: PathBuf,
    #[arg(long)]
    output: PathBuf,
}
fn main() -> Result<()> {
    let a = Args::parse();
    let guard = init_process_observability("available-joint-history")?;
    let module = guard.module(ModuleDescriptor::new(
        "available-joint-history",
        ObservabilityLayer::Research,
        trading_research::available_joint_history::PROTOCOL,
        ModuleKind::ResearchTask,
    ));
    module.started();
    let result = trading_research::available_joint_history::run(&a.history, &a.raw, &a.output);
    match &result {
        Ok(()) => module.health(
            HealthState::Healthy,
            "Seven-fold retrospective training complete; no live promotion",
        ),
        Err(e) => module.health(HealthState::Unavailable, format!("{e:#}")),
    };
    module.stopped();
    result
}
