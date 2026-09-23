use std::{
    fs,
    io::{self, Write},
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::Duration,
};

use anyhow::{Context, Result};
use chrono::Utc;
use clap::Parser;
use serde_json::Value;
use trading_infra::{
    observability::{
        HealthState, ModuleDescriptor, ModuleKind, ObservabilityLayer, init_process_observability,
    },
    storage::atomic_json,
};
use trading_research::shock_oos_supervisor::{
    SupervisorPolicy, SupervisorState, quality_from_health_documents,
};

#[derive(Debug, Parser)]
#[command(about = "Shock OOS source-quality supervisor probe")]
struct Args {
    #[arg(long)]
    session_id: String,
    #[arg(long, default_value = "http://127.0.0.1:8787/v1/liquidity/health")]
    liquidity_health_url: String,
    #[arg(long, default_value = "http://127.0.0.1:8787/v2/liquidity/health")]
    wall_health_url: String,
    #[arg(long, default_value = "http://127.0.0.1:18787/v1/status")]
    gateway_status_url: String,
    #[arg(long)]
    state_path: PathBuf,
    #[arg(long)]
    output_path: Option<PathBuf>,
    #[arg(long, default_value_t = 10_000)]
    degraded_grace_ms: i64,
    #[arg(long, default_value_t = 30_000)]
    recovery_stable_ms: i64,
    #[arg(long)]
    watch: bool,
    #[arg(long, default_value_t = 1_000)]
    interval_ms: u64,
}

fn main() -> Result<()> {
    let args = Args::parse();
    anyhow::ensure!(
        (100..=10_000).contains(&args.interval_ms),
        "interval-ms must be 100..10000"
    );
    let observability = init_process_observability("shock-oos-health-supervisor")?;
    let module = observability.module(ModuleDescriptor::new(
        "shock-oos-health-supervisor",
        ObservabilityLayer::Research,
        trading_research::shock_oos_supervisor::SUPERVISOR_PROTOCOL,
        ModuleKind::ResearchTask,
    ));
    module.started();
    let result = run(&args, &module);
    match &result {
        Ok(()) => module.health(HealthState::Stopped, "health supervisor stopped"),
        Err(error) => module.health(HealthState::Unavailable, format!("{error:#}")),
    }
    module.stopped();
    result
}

fn run(args: &Args, module: &trading_infra::observability::ModuleContext) -> Result<()> {
    let started_ms = Utc::now().timestamp_millis();
    let client = reqwest::blocking::Client::builder()
        .timeout(Duration::from_secs(3))
        .build()
        .context("build health probe client")?;
    let stopped = Arc::new(AtomicBool::new(false));
    if args.watch {
        #[cfg(unix)]
        for signal in [signal_hook::consts::SIGINT, signal_hook::consts::SIGTERM] {
            signal_hook::flag::register(signal, Arc::clone(&stopped))?;
        }
    }
    let mut state = load_state(&args.state_path, &args.session_id, started_ms)?;
    let mut last_health = None;
    loop {
        let now_ms = Utc::now().timestamp_millis();
        let liquidity = fetch_json(&client, &args.liquidity_health_url)
            .unwrap_or_else(|error| serde_json::json!({"probe_error": error.to_string()}));
        let wall = fetch_json(&client, &args.wall_health_url)
            .unwrap_or_else(|error| serde_json::json!({"probe_error": error.to_string()}));
        let gateway = fetch_json(&client, &args.gateway_status_url)
            .unwrap_or_else(|error| serde_json::json!({"probe_error": error.to_string()}));
        let quality = quality_from_health_documents(
            args.session_id.clone(),
            now_ms,
            &liquidity,
            &wall,
            &gateway,
        );
        state.advance(
            &quality,
            now_ms,
            &SupervisorPolicy {
                degraded_grace_ms: args.degraded_grace_ms,
                recovery_stable_ms: args.recovery_stable_ms,
                ..SupervisorPolicy::default()
            },
        );
        atomic_json::write_compact(&args.state_path, &state)?;
        if let Some(path) = &args.output_path {
            atomic_json::write_compact(path, &state)?;
        }
        let health = match state.phase {
            trading_research::shock_oos_supervisor::SupervisorPhase::Collecting => {
                HealthState::Healthy
            }
            trading_research::shock_oos_supervisor::SupervisorPhase::WarmingUp
            | trading_research::shock_oos_supervisor::SupervisorPhase::FullGradeStabilizing => {
                HealthState::Recovering
            }
            trading_research::shock_oos_supervisor::SupervisorPhase::DegradedGrace => {
                HealthState::Degraded
            }
            trading_research::shock_oos_supervisor::SupervisorPhase::Paused
            | trading_research::shock_oos_supervisor::SupervisorPhase::Cooldown => {
                HealthState::Unavailable
            }
        };
        if last_health != Some(health) {
            module.health(
                health,
                format!(
                    "phase={} blockers={}",
                    state.phase.as_str(),
                    state.blockers.join(",")
                ),
            );
            last_health = Some(health);
        }
        if !args.watch {
            writeln!(io::stdout(), "{}", serde_json::to_string(&state)?)?;
            break;
        }
        if stopped.load(Ordering::Relaxed) {
            break;
        }
        thread::sleep(Duration::from_millis(args.interval_ms));
    }
    Ok(())
}

fn fetch_json(client: &reqwest::blocking::Client, url: &str) -> Result<Value> {
    client
        .get(url)
        .send()
        .with_context(|| format!("request {url}"))?
        .error_for_status()
        .with_context(|| format!("unhealthy response {url}"))?
        .json()
        .with_context(|| format!("parse {url}"))
}

fn load_state(path: &PathBuf, session_id: &str, now_ms: i64) -> Result<SupervisorState> {
    match fs::read(path) {
        Ok(bytes) => match serde_json::from_slice::<SupervisorState>(&bytes) {
            Ok(state)
                if state.protocol
                    == trading_research::shock_oos_supervisor::SUPERVISOR_PROTOCOL
                    && state.session_id == session_id =>
            {
                Ok(state)
            }
            Ok(_) | Err(_) => Ok(SupervisorState::new(session_id, now_ms)),
        },
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            Ok(SupervisorState::new(session_id, now_ms))
        }
        Err(error) => Err(error).with_context(|| format!("read {}", path.display())),
    }
}
