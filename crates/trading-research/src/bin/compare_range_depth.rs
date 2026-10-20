use anyhow::Result;
use clap::Parser;
use std::path::PathBuf;
use trading_infra::observability::{
    HealthState, ModuleDescriptor, ModuleKind, ObservabilityLayer, init_process_observability,
};

#[derive(Parser)]
struct Args {
    #[arg(long)]
    depth_closed: PathBuf,
    #[arg(long)]
    reference_dir: PathBuf,
    #[arg(long)]
    output: PathBuf,
    #[arg(long)]
    start: chrono::NaiveDate,
    #[arg(long)]
    end: chrono::NaiveDate,
    #[arg(long, default_value_t = 96)]
    max_segments: usize,
}
fn main() -> Result<()> {
    let args = Args::parse();
    let guard = init_process_observability("compare-range-depth")?;
    let module = guard.module(ModuleDescriptor::new(
        "compare-range-depth",
        ObservabilityLayer::Research,
        trading_research::range_depth_parity::PROTOCOL,
        ModuleKind::ResearchTask,
    ));
    module.started();
    let result = trading_research::range_depth_parity::audit(
        &args.depth_closed,
        &args.reference_dir,
        &args.output,
        args.start,
        args.end,
        args.max_segments,
    );
    match &result {
        Ok(()) => module.health(
            HealthState::Healthy,
            "Receipt comparison completed; no model promotion",
        ),
        Err(e) => module.health(HealthState::Unavailable, format!("{e:#}")),
    };
    module.stopped();
    result
}
