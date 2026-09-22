//! First-stage causal OOF wiring for reconstructed public archives.
use anyhow::Result;
use clap::Parser;
use std::path::PathBuf;
use trading_infra::observability::{
    HealthState, ModuleDescriptor, ModuleKind, ObservabilityLayer, init_process_observability,
};

#[derive(Parser)]
struct Args {
    #[arg(long)]
    input_dir: Vec<PathBuf>,
    #[arg(long)]
    output_dir: PathBuf,
    #[arg(long, default_value_t = 30)]
    predict_batch: usize,
}

fn main() -> Result<()> {
    let a = Args::parse();
    let guard = init_process_observability("historical-walkforward-oof")?;
    let module = guard.module(ModuleDescriptor::new(
        "historical-walkforward-oof",
        ObservabilityLayer::Research,
        "historical_research_oof.v1",
        ModuleKind::ResearchTask,
    ));
    module.started();
    let result = trading_research::historical_walkforward::export_research_oof(
        &a.input_dir,
        &a.output_dir,
        a.predict_batch,
    );
    match &result {
        Ok(()) => module.health(HealthState::Healthy, "causal research OOF complete"),
        Err(e) => module.health(HealthState::Unavailable, format!("{e:#}")),
    }
    module.stopped();
    result
}
