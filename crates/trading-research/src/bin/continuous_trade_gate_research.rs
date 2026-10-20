use anyhow::Result;
use clap::Parser;
use std::path::PathBuf;
use trading_infra::observability::{
    HealthState, ModuleDescriptor, ModuleKind, ObservabilityLayer, init_process_observability,
};
use trading_research::continuous_trade_gate::{
    PROTOCOL,
    research::{RunInputs, run},
};
#[derive(Parser)]
struct Args {
    #[arg(long)]
    prior_dir: PathBuf,
    #[arg(long)]
    producer: PathBuf,
    #[arg(long)]
    collection: PathBuf,
    #[arg(long)]
    output: PathBuf,
}
fn main() -> Result<()> {
    let a = Args::parse();
    let guard = init_process_observability("continuous-trade-state-gate")?;
    let module = guard.module(ModuleDescriptor::new(
        "continuous-trade-state-gate",
        ObservabilityLayer::Research,
        PROTOCOL,
        ModuleKind::ResearchTask,
    ));
    module.started();
    let result = run(&RunInputs {
        prior_dir: &a.prior_dir,
        producer: &a.producer,
        collection: &a.collection,
        output: &a.output,
    });
    match &result {
        Ok(()) => module.health(
            HealthState::Healthy,
            "Small gate trained; frozen prior preserved; research only",
        ),
        Err(e) => module.health(HealthState::Unavailable, format!("{e:#}")),
    };
    module.stopped();
    result
}
