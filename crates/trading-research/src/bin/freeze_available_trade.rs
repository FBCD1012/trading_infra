//! Freeze the approved latest trade fold without retraining or changing weights.
use clap::Parser;
use std::path::PathBuf;
#[derive(Parser)]
struct Args {
    #[arg(long)]
    source: PathBuf,
    #[arg(long)]
    output: PathBuf,
}
fn main() -> anyhow::Result<()> {
    let _obs = trading_infra::observability::init_process_observability("freeze-available-trade")?;
    let args = Args::parse();
    trading_research::available_trade_live::freeze(
        &args.source,
        &args.output,
        chrono::Utc::now().timestamp_millis(),
    )
}
