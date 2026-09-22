//! Offline training of the fusion layer only; frozen direction and Path artifacts.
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
    #[arg(long)]
    m2_model: PathBuf,
    #[arg(long)]
    m3_model: PathBuf,
    #[arg(long)]
    m0_anchor_csv: PathBuf,
}
fn main() -> Result<()> {
    let a = Args::parse();
    let _guard = init_process_observability("train-fixed-joint-model")?;
    let observer = ComputeObserver::new(
        current_process_identity().context("missing process identity")?,
        "fixed-joint-training",
        env!("CARGO_PKG_VERSION"),
    );
    let op = observer.begin(
        ComputeOperation::new("fixed-base-fusion-training")
            .with_model_id("fixed_direction_path_joint.v1"),
    );
    match trading_research::fixed_joint_model::train(
        &a.input_dir,
        &a.output_dir,
        &a.m2_model,
        &a.m3_model,
        &a.m0_anchor_csv,
        &observer,
    ) {
        Ok(()) => {
            op.complete(ComputeOutput::new("fixed_direction_path_joint.v1"));
            Ok(())
        }
        Err(e) => {
            op.fail(&e);
            Err(e)
        }
    }
}
