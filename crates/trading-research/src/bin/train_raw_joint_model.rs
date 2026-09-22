//! Offline CLI; never promotes a model or launches market services.
use anyhow::{Context, Result};
use clap::Parser;
use std::path::PathBuf;
use trading_infra::observability::{
    compute::{ComputeObserver, ComputeOperation, ComputeOutput},
    current_process_identity, init_process_observability,
};

#[derive(Parser)]
struct Args {
    #[arg(long)]
    input_dir: PathBuf,
    #[arg(long)]
    output_dir: PathBuf,
}
fn main() -> Result<()> {
    let args = Args::parse();
    let _guard = init_process_observability("train-raw-joint-model")?;
    let observer = ComputeObserver::new(
        current_process_identity().context("missing process identity")?,
        "raw-joint-training",
        env!("CARGO_PKG_VERSION"),
    );
    let operation = observer.begin(
        ComputeOperation::new("build-train-calibrate-evaluate")
            .with_model_id("raw_joint_interaction_model.v1"),
    );
    match trading_research::raw_joint_model::train(&args.input_dir, &args.output_dir, &observer) {
        Ok(()) => {
            operation.complete(ComputeOutput::new("raw_joint_interaction_model.v1"));
            Ok(())
        }
        Err(e) => {
            operation.fail(&e);
            Err(e)
        }
    }
}
