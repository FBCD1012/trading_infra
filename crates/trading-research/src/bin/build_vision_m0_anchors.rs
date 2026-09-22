//! Offline causal replay builder, not a live anchor producer.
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
    #[arg(long, required = true)]
    archive: Vec<PathBuf>,
}
fn main() -> Result<()> {
    let a = Args::parse();
    let _guard = init_process_observability("build-vision-m0-anchors")?;
    let observer = ComputeObserver::new(
        current_process_identity().context("missing identity")?,
        "vision-m0-replay",
        env!("CARGO_PKG_VERSION"),
    );
    let op = observer.begin(ComputeOperation::new("reconstruct-pre-t0-anchors"));
    match trading_research::vision_m0_replay::build(&a.input_dir, &a.output_dir, &a.archive) {
        Ok(()) => {
            op.complete(ComputeOutput::new("vision_m0_anchor_replay.v1"));
            Ok(())
        }
        Err(e) => {
            op.fail(&e);
            Err(e)
        }
    }
}
