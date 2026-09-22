//! Offline candidate only; never replaces the live fixed joint artifact.
use anyhow::Result;
use clap::Parser;
use std::path::PathBuf;
use trading_infra::observability::{
    HealthState, ModuleDescriptor, ModuleKind, ObservabilityLayer, init_process_observability,
};
#[derive(Parser)]
struct Args {
    #[arg(long)]
    input_dir: PathBuf,
    #[arg(long)]
    output_dir: PathBuf,
}
fn main() -> Result<()> {
    let a = Args::parse();
    let guard = init_process_observability("train-interaction-only-candidate")?;
    let module = guard.module(ModuleDescriptor::new(
        "interaction-only-candidate",
        ObservabilityLayer::Research,
        "interaction_only_candidate.v1",
        ModuleKind::ResearchTask,
    ));
    module.started();
    let result = trading_research::fixed_joint_model::train_interaction_only_candidate(
        &a.input_dir,
        &a.output_dir,
    );
    match &result {
        Ok(()) => module.health(
            HealthState::Healthy,
            "candidate training complete; no live promotion",
        ),
        Err(e) => module.health(HealthState::Unavailable, format!("{e:#}")),
    };
    module.stopped();
    result
}
