use std::{fs, path::PathBuf, time::Duration};

use anyhow::{Context, Result};
use chrono::Utc;
use clap::Parser;
use serde_json::Value;
use trading_infra::storage::atomic_json;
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
}

fn main() -> Result<()> {
    let args = Args::parse();
    let now_ms = Utc::now().timestamp_millis();
    let client = reqwest::blocking::Client::builder()
        .timeout(Duration::from_secs(3))
        .build()
        .context("build health probe client")?;
    let liquidity = fetch_json(&client, &args.liquidity_health_url)
        .unwrap_or_else(|error| serde_json::json!({"probe_error": error.to_string()}));
    let wall = fetch_json(&client, &args.wall_health_url)
        .unwrap_or_else(|error| serde_json::json!({"probe_error": error.to_string()}));
    let gateway = fetch_json(&client, &args.gateway_status_url)
        .unwrap_or_else(|error| serde_json::json!({"probe_error": error.to_string()}));
    let quality =
        quality_from_health_documents(args.session_id.clone(), now_ms, &liquidity, &wall, &gateway);
    let mut state = load_state(&args.state_path, &args.session_id, now_ms)?;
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
    println!("{}", serde_json::to_string(&state)?);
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
