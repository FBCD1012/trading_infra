//! Unified historical frozen-joint replay entrypoint.
use anyhow::Result;
use clap::Parser;
use std::path::PathBuf;
use trading_infra::observability::{
    HealthState, ModuleDescriptor, ModuleKind, ObservabilityLayer, init_process_observability,
};
#[derive(Parser)]
struct Args {
    #[arg(long)]
    cache: PathBuf,
    #[arg(long)]
    start: chrono::NaiveDate,
    #[arg(long)]
    end: chrono::NaiveDate,
    #[arg(long)]
    artifact: Option<PathBuf>,
    #[arg(long)]
    candidate: Option<PathBuf>,
    #[arg(long)]
    output_dir: PathBuf,
    #[arg(long)]
    allow_download: bool,
    #[arg(long, conflicts_with = "candidate")]
    raw_dataset: bool,
}
fn main() -> Result<()> {
    let a = Args::parse();
    let guard = init_process_observability("historical-joint-replay")?;
    let module = guard.module(ModuleDescriptor::new(
        "historical-joint-replay",
        ObservabilityLayer::Research,
        "historical_joint_replay.v1",
        ModuleKind::ResearchTask,
    ));
    module.started();
    let result = if a.raw_dataset {
        if a.artifact.is_some() {
            Err(anyhow::anyhow!("raw dataset export does not load a model"))
        } else {
            trading_research::historical_joint_replay::export_raw_windows(
                &a.cache,
                a.start,
                a.end,
                &a.output_dir,
                a.allow_download,
            )
        }
    } else {
        a.artifact
            .as_deref()
            .ok_or_else(|| anyhow::anyhow!("--artifact is required unless --raw-dataset is set"))
            .and_then(|artifact| {
                trading_research::historical_joint_replay::run(
                    &a.cache,
                    a.start,
                    a.end,
                    artifact,
                    a.candidate.as_deref(),
                    &a.output_dir,
                    a.allow_download,
                )
            })
    };
    match &result {
        Ok(()) => module.health(
            HealthState::Healthy,
            "historical reconstruction complete; not live OOS",
        ),
        Err(e) => module.health(HealthState::Unavailable, format!("{e:#}")),
    };
    module.stopped();
    result
}
