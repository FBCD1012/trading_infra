//! Offline special-signal candidates; never starts or replaces live collectors.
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
    /// Train and retain 16-tree event-bootstrap candidates for all three inputs.
    #[arg(long)]
    ensemble: bool,
}
fn main() -> Result<()> {
    let args = Args::parse();
    let guard = init_process_observability("train-special-signal-models")?;
    let module = guard.module(ModuleDescriptor::new(
        "train-special-signal-models",
        ObservabilityLayer::Research,
        if args.ensemble {
            "special_signal_ensemble.v3"
        } else {
            "special_signal_tree.v2"
        },
        ModuleKind::ResearchTask,
    ));
    module.started();
    let run = if args.ensemble {
        trading_research::trade_wall_comparison::run_special_signal_ensembles
    } else {
        trading_research::trade_wall_comparison::run_special_signals
    };
    let result = run(&args.input_dir, &args.output_dir);
    match &result {
        Ok(()) => module.health(
            HealthState::Healthy,
            "special signal development training complete; not Future OOS",
        ),
        Err(e) => module.health(HealthState::Unavailable, format!("{e:#}")),
    };
    module.stopped();
    result
}
