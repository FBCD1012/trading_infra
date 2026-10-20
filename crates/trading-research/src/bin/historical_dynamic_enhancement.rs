//! Offline experiment. No trading API, live source, or model promotion.
use anyhow::Result;
use clap::Parser;
use std::path::PathBuf;
#[derive(Parser)]
struct Args {
    #[arg(long)]
    history_root: PathBuf,
    #[arg(long)]
    raw_root: PathBuf,
    #[arg(long)]
    cache: PathBuf,
    #[arg(long)]
    output: PathBuf,
    #[arg(long)]
    fetch_missing_depth: bool,
}
fn main() -> Result<()> {
    let a = Args::parse();
    trading_research::historical_dynamic_enhancement::run(
        &a.history_root,
        &a.raw_root,
        &a.cache,
        &a.output,
        a.fetch_missing_depth,
    )
}
