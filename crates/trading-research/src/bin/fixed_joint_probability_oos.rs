use anyhow::ensure;
use clap::Parser;
use std::{
    io::{self, IsTerminal, Write},
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::Duration,
};
use trading_infra::{
    observability::{
        HealthState, ModuleDescriptor, ModuleKind, ObservabilityLayer,
        compute::{ComputeObserver, ComputeOperation, ComputeOutput},
        current_process_identity, init_process_observability,
    },
    path_structure_sources::PathStructureLiquidityClient,
    process_lock::RecoverablePidLock,
    storage::atomic_json,
};
use trading_research::fixed_joint_oos::{FrozenJoint, JointOos, PROTOCOL};
use trading_research::fixed_joint_oos_display::{
    countdown_line, evaluation_card, pending_prediction, prediction_card, settlement_line,
    status_line,
};

#[derive(Parser)]
#[command(about = "Prospective frozen RAW Path interaction joint OOS; research only, no trade")]
struct Args {
    #[arg(long)]
    artifact: PathBuf,
    #[arg(long)]
    output_dir: PathBuf,
    #[arg(long, default_value = "http://127.0.0.1:8787/v1/liquidity/snapshot")]
    liquidity_url: String,
    #[arg(long, default_value_t = 250)]
    interval_ms: u64,
    #[arg(long)]
    validate_only: bool,
    #[arg(long)]
    once: bool,
}
fn main() -> anyhow::Result<()> {
    let args = Args::parse();
    ensure!(
        args.interval_ms > 0 && args.interval_ms <= 500,
        "interval-ms must be 1..500"
    );
    let obs = init_process_observability("fixed-joint-probability-oos")?;
    let module = obs.module(ModuleDescriptor::new(
        "fixed-joint-oos",
        ObservabilityLayer::Research,
        PROTOCOL,
        ModuleKind::ResearchTask,
    ));
    let identity = current_process_identity().expect("observability initialized");
    FrozenJoint::load(&args.artifact)?;
    if args.validate_only {
        writeln!(
            io::stdout(),
            "[校验通过] 固定未校准 interactive_path · RESEARCH ONLY · NO TRADE"
        )?;
        return Ok(());
    }
    std::fs::create_dir_all(&args.output_dir)?;
    let _lock = RecoverablePidLock::acquire(
        &args.output_dir.join("runtime.lock"),
        "fixed joint Future OOS",
    )?;
    let stopped = Arc::new(AtomicBool::new(false));
    let mut registrations = Vec::new();
    #[cfg(unix)]
    for signal in [signal_hook::consts::SIGINT, signal_hook::consts::SIGTERM] {
        registrations.push(signal_hook::flag::register(signal, Arc::clone(&stopped))?);
    }
    let mut oos = JointOos::open(
        &args.artifact,
        &args.output_dir,
        chrono::Utc::now().timestamp_millis(),
        identity.session_id.clone(),
        identity.run_id.clone(),
    )?;
    oos.set_clock(|| chrono::Utc::now().timestamp_millis());
    let compute = ComputeObserver::new(identity, "fixed-joint-inference", PROTOCOL);
    let client =
        PathStructureLiquidityClient::new(args.liquidity_url, Duration::from_millis(1500))?;
    writeln!(
        io::stdout(),
        "[启动] 新版联合 Future OOS · interactive_path/raw · model={} · 复用分钟线缓存，等待下一T0 · RESEARCH ONLY · NO TRADE",
        &oos.model_sha256[..12]
    )?;
    let mut last_status = String::new();
    let mut emitted_predictions = oos.predictions.len();
    let mut emitted_settlements = oos.settlements.len();
    let interactive = io::stdout().is_terminal();
    let mut countdown_open = false;
    let mut last_countdown_second = -1;
    if let Some(p) = pending_prediction(&oos.predictions, &oos.settlements) {
        writeln!(
            io::stdout(),
            "[恢复] 以下为账本中原有的冻结预测，不是重新计算"
        )?;
        writeln!(io::stdout(), "{}", prediction_card(p))?;
    }
    print_evaluation(&args.output_dir, &oos.model_sha256)?;
    module.health(HealthState::Starting, "prospective market history preheat");
    while !stopped.load(Ordering::Relaxed) {
        let requested = chrono::Utc::now().timestamp_millis();
        match client.fetch_fresh(requested, 2000) {
            Ok(facts) => {
                let now = chrono::Utc::now().timestamp_millis();
                let operation = compute.begin(
                    ComputeOperation::new("frozen_joint_tick")
                        .with_symbol("BTCUSDT")
                        .with_model_id(oos.model_sha256.clone())
                        .with_protocol_version(PROTOCOL),
                );
                match oos.tick(&facts, now) {
                    Ok(()) => operation.complete(
                        ComputeOutput::new(PROTOCOL).with_quality("status", oos.status.clone()),
                    ),
                    Err(e) => {
                        operation.fail(&e);
                        // Rejected market inputs return Ok with rejection evidence.
                        // Propagated errors include durability failures: never disguise them as a reconnect.
                        return Err(e);
                    }
                }
            }
            Err(e) => {
                tracing::debug!(error_chain=%format!("{e:#}"),"joint source fetch failed");
                oos.disconnected(chrono::Utc::now().timestamp_millis())?;
                if args.once {
                    return Err(e);
                }
            }
        }
        if oos.status != last_status {
            finish_countdown(&mut countdown_open)?;
            if oos.status.starts_with("DEGRADED") {
                module.health(HealthState::Degraded, &oos.status);
            } else if oos.status == "WARMING_UP" {
                module.health(HealthState::Starting, "preheating");
            } else {
                module.health(HealthState::Healthy, &oos.status);
            }
            writeln!(io::stdout(), "{}", status_line(&oos.status))?;
            last_status = oos.status.clone();
        }
        let evaluation_changed = oos.predictions.len() != emitted_predictions
            || oos.settlements.len() != emitted_settlements;
        for p in &oos.predictions[emitted_predictions..] {
            finish_countdown(&mut countdown_open)?;
            writeln!(io::stdout(), "{}", prediction_card(p))?;
        }
        emitted_predictions = oos.predictions.len();
        for s in &oos.settlements[emitted_settlements..] {
            finish_countdown(&mut countdown_open)?;
            let p = oos.predictions.iter().find(|p| p.event_id == s.event_id);
            writeln!(io::stdout(), "{}", settlement_line(s, p))?;
        }
        emitted_settlements = oos.settlements.len();
        if evaluation_changed {
            finish_countdown(&mut countdown_open)?;
            print_evaluation(&args.output_dir, &oos.model_sha256)?;
        }
        let now = chrono::Utc::now().timestamp_millis();
        if interactive && !args.once && now / 1000 != last_countdown_second {
            if let Some(p) = pending_prediction(&oos.predictions, &oos.settlements) {
                write!(
                    io::stdout(),
                    "\r\x1b[2K{}",
                    countdown_line(p, now, &oos.status)
                )?;
                io::stdout().flush()?;
                countdown_open = true;
            } else {
                finish_countdown(&mut countdown_open)?;
            }
            last_countdown_second = now / 1000;
        }
        if args.once {
            break;
        }
        thread::sleep(Duration::from_millis(args.interval_ms));
    }
    oos.status = "STOPPED".into();
    finish_countdown(&mut countdown_open)?;
    oos.report(chrono::Utc::now().timestamp_millis())?;
    #[cfg(unix)]
    for id in registrations {
        signal_hook::low_level::unregister(id);
    }
    Ok(())
}

fn print_evaluation(output_dir: &Path, model_sha256: &str) -> io::Result<()> {
    let card = atomic_json::read::<serde_json::Value>(&output_dir.join("report.json"))
        .and_then(|report| evaluation_card(&report, model_sha256));
    match card {
        Ok(card) => writeln!(io::stdout(), "{card}"),
        Err(error) => {
            // Display errors must not interrupt inference or fabricate metrics.
            tracing::warn!(event_code = "joint.evaluation_display_unavailable",
                error_chain = %format!("{error:#}"), "joint evaluation report unavailable");
            writeln!(
                io::stdout(),
                "[OOS评估] 指标不可用｜报告读取或校验失败，详见后台Trace"
            )
        }
    }
}

fn finish_countdown(open: &mut bool) -> io::Result<()> {
    if *open {
        writeln!(io::stdout())?;
        *open = false;
    }
    Ok(())
}
