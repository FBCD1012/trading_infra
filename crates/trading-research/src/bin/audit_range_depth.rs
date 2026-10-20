use anyhow::Result;
use clap::Parser;
use std::path::PathBuf;
use trading_infra::observability::{
    HealthState, ModuleDescriptor, ModuleKind, ObservabilityLayer, init_process_observability,
};

#[derive(Parser)]
struct Args {
    #[arg(long)]
    depth_closed: PathBuf,
    #[arg(long)]
    output: PathBuf,
    #[arg(long, default_value_t = 24)]
    max_segments: usize,
}
fn main() -> Result<()> {
    let args = Args::parse();
    let guard = init_process_observability("audit-range-depth")?;
    let module = guard.module(ModuleDescriptor::new(
        "audit-range-depth",
        ObservabilityLayer::Research,
        "range_depth_snapshot_audit.v1",
        ModuleKind::ResearchTask,
    ));
    module.started();
    let result = trading_research::range_depth_audit::audit_closed_snapshots(
        &args.depth_closed,
        &args.output,
        args.max_segments,
    );
    match &result {
        Ok(()) => module.health(
            HealthState::Healthy,
            "Closed snapshot footprint audit complete; no live or model promotion",
        ),
        Err(error) => module.health(HealthState::Unavailable, format!("{error:#}")),
    };
    module.stopped();
    result
}
