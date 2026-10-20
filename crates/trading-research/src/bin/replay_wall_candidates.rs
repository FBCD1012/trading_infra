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
}
fn main() -> Result<()> {
    let args = Args::parse();
    let guard = init_process_observability("replay-wall-candidates")?;
    let module = guard.module(ModuleDescriptor::new(
        "replay-wall-candidates",
        ObservabilityLayer::Research,
        trading_research::wall_candidate_replay::REPLAY_PROTOCOL,
        ModuleKind::ResearchTask,
    ));
    module.started();
    let result = trading_research::wall_candidate_replay::build_depth_candidates(
        &args.depth_closed,
        &args.output,
    );
    match &result {
        Ok(()) => module.health(
            HealthState::Healthy,
            "V3 historical reconstruction complete; not Future OOS",
        ),
        Err(error) => module.health(HealthState::Unavailable, format!("{error:#}")),
    };
    module.stopped();
    result
}
