use anyhow::Result;
use clap::Parser;
use std::path::PathBuf;
use trading_infra::observability::{
    HealthState, ModuleDescriptor, ModuleKind, ObservabilityLayer, init_process_observability,
};
#[derive(Parser)]
struct Args {
    #[arg(long)]
    input: PathBuf,
    #[arg(long)]
    output: PathBuf,
    /// Preserve the complete interactive joint artifact as the phase-180 anchor.
    #[arg(long)]
    frozen_joint: Option<PathBuf>,
    /// Official replay directories for paired expanding historical backtesting.
    #[arg(long, requires = "frozen_joint")]
    official_replay: Vec<PathBuf>,
    /// Compare calibration and direct boosting against an existing rolling run.
    #[arg(long, requires = "frozen_joint", conflicts_with = "official_replay")]
    compare_nonlinear: bool,
    /// Retrain identical nonlinear pipelines with four direct input subsets.
    #[arg(long, requires = "frozen_joint", conflicts_with_all = ["official_replay", "compare_nonlinear"])]
    ablate_trade: bool,
}
fn main() -> Result<()> {
    let a = Args::parse();
    let guard = init_process_observability("train-microstructure-joint")?;
    let module = guard.module(ModuleDescriptor::new(
        "train-microstructure-joint",
        ObservabilityLayer::Research,
        "microstructure_joint_stack.v1",
        ModuleKind::ResearchTask,
    ));
    module.started();
    let result = if let Some(frozen) = &a.frozen_joint {
        if a.ablate_trade {
            trading_research::microstructure_joint_model::preserved_joint::nonlinear::run_ablation(
                &a.input, frozen, &a.output,
            )
        } else if a.compare_nonlinear {
            trading_research::microstructure_joint_model::preserved_joint::nonlinear::run(
                &a.input, frozen, &a.output,
            )
        } else if !a.official_replay.is_empty() {
            trading_research::microstructure_joint_model::preserved_joint::rolling::run(
                &a.input,
                frozen,
                &a.official_replay,
                &a.output,
            )
        } else {
            trading_research::microstructure_joint_model::preserved_joint::train(
                &a.input, frozen, &a.output,
            )
        }
    } else {
        trading_research::microstructure_joint_model::train(&a.input, &a.output)
    };
    match &result {
        Ok(()) => module.health(HealthState::Healthy, "joint stack training complete"),
        Err(e) => module.health(HealthState::Unavailable, format!("{e:#}")),
    };
    module.stopped();
    result
}
