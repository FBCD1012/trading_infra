use anyhow::Result;
use clap::Parser;
use std::path::PathBuf;
use trading_infra::observability::{
    HealthState, ModuleDescriptor, ModuleKind, ObservabilityLayer, init_process_observability,
};
#[derive(Parser)]
struct Args {
    #[arg(long)]
    source: PathBuf,
    #[arg(long)]
    output: PathBuf,
    /// Use a continuous common certified radius and exact price-level evidence.
    #[arg(long)]
    continuous: bool,
}
fn main() -> Result<()> {
    let args = Args::parse();
    let guard = init_process_observability("adaptive-near-research")?;
    let module = guard.module(ModuleDescriptor::new(
        "adaptive-near-research",
        ObservabilityLayer::Research,
        if args.continuous {
            trading_research::adaptive_near_research::CONTINUOUS_PROTOCOL
        } else {
            trading_research::adaptive_near_research::PROTOCOL
        },
        ModuleKind::ResearchTask,
    ));
    module.started();
    let run = if args.continuous {
        trading_research::adaptive_near_research::run_continuous
    } else {
        trading_research::adaptive_near_research::run
    };
    let result = run(&args.source, &args.output);
    match &result {
        Ok(()) => module.health(
            HealthState::Healthy,
            "Adaptive near research complete; no live promotion",
        ),
        Err(e) => module.health(HealthState::Unavailable, format!("{e:#}")),
    };
    module.stopped();
    result
}
