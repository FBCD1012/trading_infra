//! Research-only matched trade, wall and combined forest experiment.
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
    #[arg(long, requires = "reference_report")]
    all_stages: bool,
    #[arg(long, requires = "all_stages")]
    reference_report: Option<PathBuf>,
}
fn main() -> Result<()> {
    let args = Args::parse();
    let guard = init_process_observability("train-trade-wall-models")?;
    let module = guard.module(ModuleDescriptor::new(
        "train-trade-wall-models",
        ObservabilityLayer::Research,
        "trade_wall_comparison.v1",
        ModuleKind::ResearchTask,
    ));
    module.started();
    let result = if let Some(reference) = args.reference_report {
        trading_research::trade_wall_comparison::run_all_stages(
            &args.input_dir,
            &args.output_dir,
            &reference,
        )
    } else {
        trading_research::trade_wall_comparison::run(&args.input_dir, &args.output_dir)
    };
    match &result {
        Ok(()) => module.health(HealthState::Healthy, "offline comparison complete"),
        Err(e) => module.health(HealthState::Unavailable, format!("{e:#}")),
    };
    module.stopped();
    result
}
