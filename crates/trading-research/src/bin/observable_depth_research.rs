use anyhow::Result;
use clap::Parser;
use std::path::PathBuf;
use trading_infra::observability::{
    HealthState, ModuleDescriptor, ModuleKind, ObservabilityLayer, init_process_observability,
};
#[derive(Parser)]
struct Args {
    #[arg(long)]
    tape: PathBuf,
    #[arg(long)]
    base_dir: PathBuf,
    #[arg(long)]
    output: PathBuf,
    #[arg(long)]
    start: chrono::NaiveDate,
    #[arg(long)]
    end: chrono::NaiveDate,
    #[arg(long)]
    gate_start: chrono::NaiveDate,
    #[arg(long)]
    test_start: chrono::NaiveDate,
}
fn main() -> Result<()> {
    let args = Args::parse();
    let guard = init_process_observability("observable-depth-research")?;
    let module = guard.module(ModuleDescriptor::new(
        "observable-depth-research",
        ObservabilityLayer::Research,
        trading_research::observable_depth_dataset::DATASET_PROTOCOL,
        ModuleKind::ResearchTask,
    ));
    module.started();
    let ms = |d: chrono::NaiveDate| d.and_hms_opt(0, 0, 0).unwrap().and_utc().timestamp_millis();
    let result = trading_research::observable_depth_dataset::run(
        &args.tape,
        &args.base_dir,
        &args.output,
        ms(args.start),
        ms(args.end),
        ms(args.gate_start),
        ms(args.test_start),
    );
    match &result {
        Ok(()) => module.health(
            HealthState::Healthy,
            "Observable depth research completed; no live promotion",
        ),
        Err(e) => module.health(HealthState::Unavailable, format!("{e:#}")),
    };
    module.stopped();
    result
}
