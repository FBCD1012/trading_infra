use std::{path::PathBuf, thread, time::Duration};

use clap::Parser;
use trading_infra::{
    liquidity_wall_v2_client::LiquidityWallV2Client,
    observability::{
        HealthState, ModuleDescriptor, ModuleKind, ObservabilityLayer, init_process_observability,
    },
    process_lock::RecoverablePidLock,
};
use trading_research::ten_minute_joint_shadow::{
    JOINT_SHADOW_RUNTIME_LOCK_FILE, JointShadowPolicyV1, JointShadowProgressV1,
    render_joint_progress_line, render_joint_snapshot, update_joint_shadow_from_dirs,
};
use trading_research::ten_minute_joint_wall::JointWallAlignedCollectorV1;

#[derive(Debug, Parser)]
#[command(about = "Standalone M2/M3 + raw Path Risk V2 research shadow")]
struct Args {
    #[arg(long)]
    m2_dir: PathBuf,
    #[arg(long)]
    path_risk_dir: PathBuf,
    #[arg(long)]
    output_dir: PathBuf,
    #[arg(long, default_value_t = 5)]
    interval_sec: u64,
    #[arg(long, default_value = "http://127.0.0.1:8787/v2/liquidity/snapshot")]
    wall_v2_endpoint: String,
    #[arg(long, default_value_t = 250)]
    wall_v2_timeout_ms: u64,
    #[arg(long)]
    once: bool,
}

fn main() -> anyhow::Result<()> {
    let args = Args::parse();
    let observability = init_process_observability("ten-minute-joint-shadow")?;
    let research_module = observability.module(ModuleDescriptor::new(
        "joint-shadow",
        ObservabilityLayer::Analysis,
        env!("CARGO_PKG_VERSION"),
        ModuleKind::Analyzer,
    ));
    research_module.health(HealthState::Healthy, "joint shadow initialized");
    anyhow::ensure!(args.interval_sec > 0, "interval-sec must be positive");
    std::fs::create_dir_all(&args.output_dir)?;
    let _runtime_lock = RecoverablePidLock::acquire(
        &args.output_dir.join(JOINT_SHADOW_RUNTIME_LOCK_FILE),
        "M2/M3 + Path Risk joint shadow is already running",
    )?;
    let policy = JointShadowPolicyV1::default();
    let wall_client = LiquidityWallV2Client::new(
        args.wall_v2_endpoint,
        Duration::from_millis(args.wall_v2_timeout_ms),
    )?;
    let mut wall_collector = JointWallAlignedCollectorV1::open(&args.output_dir)?;
    println!("[启动] M2/M3 + Path Risk 联合影子 · RESEARCH ONLY · NO TRADE");
    let mut last_render = String::new();
    let mut last_joint_update_ms: Option<i64> = None;
    loop {
        if let Ok(snapshot) = wall_client.fetch_snapshot() {
            wall_collector.record_snapshot(snapshot)?;
        }
        let now_ms = chrono::Utc::now().timestamp_millis();
        let joint_update_due = args.once
            || last_joint_update_ms.is_none_or(|last| {
                now_ms.saturating_sub(last) >= (args.interval_sec as i64).saturating_mul(1_000)
            });
        if !joint_update_due {
            thread::sleep(Duration::from_secs(1));
            continue;
        }
        let update = update_joint_shadow_from_dirs(
            &args.m2_dir,
            &args.path_risk_dir,
            &args.output_dir,
            now_ms,
            &policy,
        )?;
        last_joint_update_ms = Some(now_ms);
        for event in &update.state.events {
            if wall_collector.can_align_evaluation(&event.evaluation) {
                wall_collector.upsert_evaluation(&event.evaluation, event.settlement.as_ref())?;
            }
        }
        if let Some(progress_line) = render_joint_progress_line(&update.progress) {
            if progress_line != last_render {
                println!("{progress_line}");
                last_render = progress_line;
            }
        } else if update.progress == JointShadowProgressV1::Updated
            || last_render.is_empty()
            || last_render.starts_with("[等待上游]")
        {
            let rendered = render_joint_snapshot(&update.state, &update.report)?;
            if rendered != last_render {
                println!("{rendered}");
                last_render = rendered;
            }
        }
        if args.once {
            break;
        }
        thread::sleep(Duration::from_secs(1));
    }
    Ok(())
}
