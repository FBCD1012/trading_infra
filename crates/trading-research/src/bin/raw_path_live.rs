//! Display/CLI for standalone frozen RAW-trained path inference; not a recorder.
use anyhow::ensure;
use clap::Parser;
use std::{
    io::{self, Write},
    path::PathBuf,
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
use trading_research::{
    raw_path_live::{PROTOCOL, PathLive, PredictionSink, load_model_bound},
    raw_path_live_display::{prediction_card, status_line},
};

#[derive(Parser)]
#[command(
    about = "Standalone latest frozen RAW-trained path quantile inference; research only, no trade"
)]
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
        (1..=500).contains(&args.interval_ms),
        "interval-ms must be 1..500"
    );
    let obs = init_process_observability("raw-path-model-live")?;
    let module = obs.module(ModuleDescriptor::new(
        "raw-path-live",
        ObservabilityLayer::Research,
        PROTOCOL,
        ModuleKind::ResearchTask,
    ));
    let identity = current_process_identity().expect("observability initialized");
    let session_id = identity.session_id.clone();
    let run_id = identity.run_id.clone();
    let (model, hash) = load_model_bound(&args.artifact)?;
    if args.validate_only {
        writeln!(
            io::stdout(),
            "[校验通过] 新版路径模型 · model={} · 未校准 · RESEARCH ONLY · NO TRADE",
            &hash[..12]
        )?;
        return Ok(());
    }
    std::fs::create_dir_all(&args.output_dir)?;
    let _lock = RecoverablePidLock::acquire(
        &args.output_dir.join("runtime.lock"),
        "standalone RAW path inference",
    )?;
    let mut sink = PredictionSink::open(&args.output_dir, &hash)?;
    let mut engine = PathLive::new(
        model,
        hash.clone(),
        chrono::Utc::now().timestamp_millis(),
        identity.session_id.clone(),
        identity.run_id.clone(),
    )?;
    engine.set_clock(|| chrono::Utc::now().timestamp_millis());
    let compute = ComputeObserver::new(identity, "raw-path-inference", PROTOCOL);
    let client =
        PathStructureLiquidityClient::new(args.liquidity_url, Duration::from_millis(1500))?;
    let stopped = Arc::new(AtomicBool::new(false));
    let mut registrations = Vec::new();
    #[cfg(unix)]
    for signal in [signal_hook::consts::SIGINT, signal_hook::consts::SIGTERM] {
        registrations.push(signal_hook::flag::register(signal, Arc::clone(&stopped))?);
    }
    writeln!(
        io::stdout(),
        "[启动] 新版路径模型实时推理 · model={} · 第120/180秒输出 · 不运行RAW采集器 · RESEARCH ONLY · NO TRADE",
        &hash[..12]
    )?;
    let mut last_status = String::new();
    while !stopped.load(Ordering::Relaxed) {
        let requested = chrono::Utc::now().timestamp_millis();
        match client.fetch_fresh(requested, 2000) {
            Ok(facts) => {
                let now = chrono::Utc::now().timestamp_millis();
                let op = compute.begin(
                    ComputeOperation::new("frozen_path_tick")
                        .with_symbol("BTCUSDT")
                        .with_model_id(hash.clone())
                        .with_protocol_version(PROTOCOL),
                );
                let predictions = engine.tick(&facts, now)?;
                if engine.status.starts_with("DEGRADED:") {
                    op.reject(engine.status.clone(), "path input rejected");
                } else {
                    op.complete(
                        ComputeOutput::new(PROTOCOL).with_quality("status", engine.status.clone()),
                    );
                }
                for p in predictions {
                    if let Err(error) = sink.persist(&p) {
                        module.error(
                            "research.persist.failed",
                            "path prediction persistence failed; stopping inference",
                            &error,
                        );
                        module.health(HealthState::Unavailable, "prediction writer unavailable");
                        return Err(error);
                    }
                    writeln!(io::stdout(), "{}", prediction_card(&p))?;
                }
            }
            Err(e) => {
                module.error(
                    "source.fetch_failed",
                    "path inference source unavailable",
                    &e,
                );
                engine.disconnected(chrono::Utc::now().timestamp_millis());
                if args.once {
                    return Err(e);
                }
            }
        }
        if engine.status != last_status {
            module.health(
                if engine.status.starts_with("DEGRADED:") {
                    HealthState::Degraded
                } else {
                    HealthState::Healthy
                },
                &engine.status,
            );
            writeln!(io::stdout(), "{}", status_line(&engine.status))?;
            atomic_json::write_pretty_fully_durable(
                &args.output_dir.join("status.json"),
                &serde_json::json!({"schema_version":"raw_path_live_status.v1","status":engine.status,"updated_at_ms":chrono::Utc::now().timestamp_millis(),"model_sha256":hash,"session_id":session_id,"run_id":run_id,"actionable":false}),
            )?;
            last_status = engine.status.clone();
        }
        if args.once {
            break;
        }
        thread::sleep(Duration::from_millis(args.interval_ms));
    }
    module.stopped();
    atomic_json::write_pretty_fully_durable(
        &args.output_dir.join("status.json"),
        &serde_json::json!({"schema_version":"raw_path_live_status.v1","status":"STOPPED","updated_at_ms":chrono::Utc::now().timestamp_millis(),"model_sha256":hash,"session_id":session_id,"run_id":run_id,"actionable":false}),
    )?;
    #[cfg(unix)]
    for id in registrations {
        signal_hook::low_level::unregister(id);
    }
    Ok(())
}
