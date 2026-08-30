use std::{path::PathBuf, thread, time::Duration};

use clap::Parser;
use trading_research::ten_minute_joint_shadow::{
    JointShadowPolicyV1, JointShadowProgressV1, build_joint_shadow_audit_summary,
    render_joint_event_lines, render_joint_progress_line, update_joint_shadow_from_dirs,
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
            && let Some(event) = update.state.events.last()
        {
            let rendered = render_joint_event_lines(event).join("\n");
            if rendered != last_render {
                let audit = build_joint_shadow_audit_summary(&update.state)?;
                println!("{rendered}");
                println!(
                    "[累计] 审计窗口={} · 准入窗口={} · 有效完整={} · 已结算={} · 历史陈旧无效={} · 联合概率=未训练",
                    audit.audit_windows,
                    audit.admitted_windows,
                    audit.complete_windows,
                    update.report.settled_windows,
                    audit.stale_invalid_windows,
                );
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
