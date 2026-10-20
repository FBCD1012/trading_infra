//! Package the audited fold without fitting or changing any coefficient.
use clap::Parser;
use std::path::PathBuf;
#[derive(Parser)]
struct Args {
    #[arg(long)]
    base_dir: PathBuf,
    #[arg(long)]
    family: PathBuf,
    #[arg(long)]
    output: PathBuf,
}
fn main() -> anyhow::Result<()> {
    let _obs = trading_infra::observability::init_process_observability("freeze-dynamic-joint")?;
    let a = Args::parse();
    trading_research::dynamic_joint_live::bundle::freeze(
        &a.base_dir,
        &a.family,
        &a.output,
        chrono::Utc::now().timestamp_millis(),
    )
}
