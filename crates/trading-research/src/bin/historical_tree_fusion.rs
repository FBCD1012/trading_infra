//! Offline non-logit fusion comparison on immutable causal OOF evidence.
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
    let guard = init_process_observability("historical-tree-fusion")?;
    let module = guard.module(ModuleDescriptor::new(
        "historical-tree-fusion",
        ObservabilityLayer::Research,
        "historical_tree_fusion_comparison.v1",
        ModuleKind::ResearchTask,
    ));
    module.started();
    let result = trading_research::historical_tree_fusion::compare_oof(&a.input_dir, &a.output_dir);
    match &result {
        Ok(()) => module.health(HealthState::Healthy, "exploratory comparison complete"),
        Err(e) => module.health(HealthState::Unavailable, format!("{e:#}")),
    }
    module.stopped();
    result
}
