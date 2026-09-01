use std::{path::PathBuf, thread, time::Duration};

use clap::Parser;
use trading_infra::process_lock::RecoverablePidLock;
use trading_research::ten_minute_joint_shadow::{
    JOINT_SHADOW_RUNTIME_LOCK_FILE, JointShadowPolicyV1, JointShadowProgressV1,
    render_joint_progress_line, render_joint_snapshot, update_joint_shadow_from_dirs,
};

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
    #[arg(long)]
    once: bool,
}

fn main() -> anyhow::Result<()> {
    let args = Args::parse();
    anyhow::ensure!(args.interval_sec > 0, "interval-sec must be positive");
    std::fs::create_dir_all(&args.output_dir)?;
    let _runtime_lock = RecoverablePidLock::acquire(
        &args.output_dir.join(JOINT_SHADOW_RUNTIME_LOCK_FILE),
        "M2/M3 + Path Risk joint shadow is already running",
    )?;
    let policy = JointShadowPolicyV1::default();
    println!("[启动] M2/M3 + Path Risk 联合影子 · RESEARCH ONLY · NO TRADE");
    let mut last_render = String::new();
    loop {
        let now_ms = chrono::Utc::now().timestamp_millis();
        let update = update_joint_shadow_from_dirs(
            &args.m2_dir,
            &args.path_risk_dir,
            &args.output_dir,
            now_ms,
            &policy,
        )?;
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
        thread::sleep(Duration::from_secs(args.interval_sec));
    }
    Ok(())
}
