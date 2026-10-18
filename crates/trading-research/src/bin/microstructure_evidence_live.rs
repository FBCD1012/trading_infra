use anyhow::{Result, ensure};
use chrono::Utc;
use clap::Parser;
use signal_hook::{
    consts::signal::{SIGINT, SIGTERM},
    flag,
};
use std::{
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::Duration,
};
use trading_research::microstructure_evidence_live::LiveEvidenceSidecar;

#[derive(Parser)]
#[command(about = "Read-only persisted microstructure evidence sidecar; no model or trade writes")]
struct Args {
    #[arg(long)]
    input_dir: PathBuf,
    #[arg(long)]
    output_dir: PathBuf,
    #[arg(long, default_value_t = 500)]
    poll_ms: u64,
    #[arg(long)]
    once: bool,
}

fn now_ms() -> i64 {
    Utc::now().timestamp_millis()
}

fn main() -> Result<()> {
    let args = Args::parse();
    ensure!(args.poll_ms >= 100, "LIVE_EVIDENCE_POLL_INTERVAL");
    let stop = Arc::new(AtomicBool::new(false));
    flag::register(SIGINT, Arc::clone(&stop))?;
    flag::register(SIGTERM, Arc::clone(&stop))?;
    let mut sidecar = LiveEvidenceSidecar::open(&args.input_dir, &args.output_dir)?;
    eprintln!("[启动] 微观结构证据旁路｜只读持久化输入｜不修改模型、预测、结算｜NO TRADE");
    loop {
        let summary = sidecar.scan_once(now_ms())?;
        if summary.emitted > 0 {
            eprintln!(
                "[证据] 新增{}｜已存在{}｜输入{}",
                summary.emitted, summary.existing, summary.discovered
            );
        }
        if args.once || stop.load(Ordering::Relaxed) {
            break;
        }
        thread::sleep(Duration::from_millis(args.poll_ms));
    }
    sidecar.shutdown(now_ms())?;
    eprintln!("[停止] 证据旁路已同步自己的检查点并退出");
    Ok(())
}
