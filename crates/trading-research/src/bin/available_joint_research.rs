use anyhow::Result;
use clap::Parser;
use std::path::PathBuf;
use trading_infra::observability::{
    HealthState, ModuleDescriptor, ModuleKind, ObservabilityLayer, init_process_observability,
};
#[derive(Parser)]
struct Args {
    #[arg(long)]
    raw: PathBuf,
    #[arg(long)]
    base: PathBuf,
    #[arg(long)]
    local: PathBuf,
    #[arg(long)]
    aggregate_archive: Vec<PathBuf>,
    #[arg(long)]
    output: PathBuf,
}
fn main() -> Result<()> {
    let a = Args::parse();
    let guard = init_process_observability("available-joint-research")?;
    let module = guard.module(ModuleDescriptor::new(
        "available-joint-research",
        ObservabilityLayer::Research,
        trading_research::available_joint::PROTOCOL,
        ModuleKind::ResearchTask,
    ));
    module.started();
    let result = trading_research::available_joint_research::run(
        &trading_research::available_joint_research::RunInputs {
            raw: &a.raw,
            base: &a.base,
            local: &a.local,
            aggregate_roots: a.aggregate_archive,
            output: &a.output,
        },
    );
    match &result {
        Ok(()) => module.health(
            HealthState::Healthy,
            "Retrospective training complete; no live promotion",
        ),
        Err(e) => module.health(HealthState::Unavailable, format!("{e:#}")),
    };
    module.stopped();
    result
}
