use std::{
    io::{self, IsTerminal, Write},
    path::PathBuf,
    thread,
    time::Duration,
};

use clap::Parser;
use trading_infra::{
    observability::{
        HealthState, ModuleDescriptor, ModuleKind, ObservabilityLayer, init_process_observability,
    },
    process_lock::RecoverablePidLock,
};
use trading_research::ten_minute_joint_probability::{
    JointProbabilityTerminalRenderer, joint_probability_oos_records,
    load_joint_probability_artifact, update_joint_probability_oos,
};
use trading_research::ten_minute_joint_shadow::JOINT_SHADOW_STATE_FILE;

#[derive(Debug, Parser)]
#[command(about = "Future OOS for the frozen M2/M3 + PathRisk joint probability candidate")]
struct Args {
    #[arg(long)]
    artifact: PathBuf,
    #[arg(long)]
    joint_shadow_dir: PathBuf,
    #[arg(long)]
    output_dir: PathBuf,
    #[arg(long, default_value_t = 1)]
    interval_sec: u64,
    #[arg(long)]
    once: bool,
}

fn main() -> anyhow::Result<()> {
    let args = Args::parse();
    let observability = init_process_observability("ten-minute-joint-probability-oos")?;
    let research_module = observability.module(ModuleDescriptor::new(
        "joint-probability-oos",
        ObservabilityLayer::Research,
        env!("CARGO_PKG_VERSION"),
        ModuleKind::ResearchTask,
    ));
    research_module.health(HealthState::Healthy, "OOS evaluator initialized");
    anyhow::ensure!(args.interval_sec > 0, "interval-sec must be positive");
    let artifact = load_joint_probability_artifact(&args.artifact)?;
    std::fs::create_dir_all(&args.output_dir)?;
    let _lock = RecoverablePidLock::acquire(
        &args
            .output_dir
            .join("joint_probability_oos_runtime_v1.lock"),
        "ten-minute joint probability Future OOS",
    )?;
    println!(
        "[启动] 联合概率 Future OOS · model={} · RESEARCH ONLY · NO TRADE",
        artifact.model_version
    );
    let is_tty = io::stdout().is_terminal();
    let mut renderer = JointProbabilityTerminalRenderer::default();
    let mut stdout = io::stdout().lock();
    let source_state_path = args.joint_shadow_dir.join(JOINT_SHADOW_STATE_FILE);
    let mut source_modified = None;
    let mut source_observed_at_ms = None;
    let mut cached_update = None;
    loop {
        let now_ms = chrono::Utc::now().timestamp_millis();
        let modified = std::fs::metadata(&source_state_path)?.modified()?;
        if cached_update.is_none() || source_modified != Some(modified) {
            let update = update_joint_probability_oos(
                &artifact,
                &args.joint_shadow_dir,
                &args.output_dir,
                now_ms,
            )?;
            source_observed_at_ms = Some(now_ms.saturating_sub(update.source_age_ms));
            source_modified = Some(modified);
            cached_update = Some(update);
        }
        let update = cached_update
            .as_mut()
            .expect("joint OOS update initialized");
        if let Some(observed_at_ms) = source_observed_at_ms {
            update.source_age_ms = now_ms.saturating_sub(observed_at_ms);
        }
        let output = renderer.render(joint_probability_oos_records(update, now_ms), is_tty);
        stdout.write_all(output.as_bytes())?;
        stdout.flush()?;
        if args.once {
            break;
        }
        thread::sleep(Duration::from_secs(args.interval_sec));
    }
    stdout.write_all(renderer.finish(is_tty).as_bytes())?;
    stdout.flush()?;
    Ok(())
}
