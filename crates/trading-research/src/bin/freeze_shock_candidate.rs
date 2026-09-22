//! Freeze one historical shock-state definition for prospective research-only OOS.
use anyhow::{Context, Result, ensure};
use chrono::NaiveDate;
use clap::Parser;
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::io::{BufRead, BufReader};
use std::path::PathBuf;
use trading_infra::{
    observability::{
        HealthState, ModuleDescriptor, ModuleKind, ObservabilityLayer, init_process_observability,
    },
    storage::atomic_json,
};
use trading_research::{
    raw_joint_model::sha,
    shock_response::{FrozenShockCandidate, ShockState, StateThresholds},
};

#[derive(Parser)]
struct Args {
    #[arg(long)]
    input_dir: PathBuf,
    #[arg(long)]
    output: PathBuf,
}

fn freeze(args: &Args) -> Result<()> {
    ensure!(
        !args.output.exists(),
        "immutable frozen candidate already exists"
    );
    let report: Value = atomic_json::read(&args.input_dir.join("report.json"))?;
    ensure!(
        report["schema_version"] == "shock_response_exhaustion_research.v1"
            && report["status"] == "COMPLETE_EXPLORATORY"
            && report["research_only"] == true
            && report["actionable"] == false
            && report["release_ready"] == false,
        "source run is not eligible for research-only freezing"
    );
    ensure!(
        sha(&args.input_dir.join("dataset.jsonl"))?
            == report["dataset_sha256"]
                .as_str()
                .context("missing dataset SHA")?,
        "source dataset changed"
    );
    ensure!(
        sha(&args.input_dir.join("models.json"))?
            == report["models_sha256"]
                .as_str()
                .context("missing model SHA")?,
        "source models changed"
    );
    let models: Value = atomic_json::read(&args.input_dir.join("models.json"))?;
    let model_map = models["models"].as_object().context("missing model map")?;
    let mut threshold_values = model_map
        .values()
        .map(|model| model["state_thresholds"].clone());
    let first = threshold_values.next().context("empty model map")?;
    ensure!(
        threshold_values.all(|value| value == first),
        "source groups do not share one frozen state threshold contract"
    );
    let thresholds: StateThresholds = serde_json::from_value(first)?;
    let start = NaiveDate::parse_from_str(
        report["start"].as_str().context("missing training start")?,
        "%Y-%m-%d",
    )?
    .and_hms_opt(0, 0, 0)
    .unwrap()
    .and_utc()
    .timestamp_millis();
    let model_code_sha256 = format!(
        "{:x}",
        Sha256::digest(include_bytes!("../shock_response.rs"))
    );
    let mut inspected_through_ms = i64::MIN;
    for line in BufReader::new(std::fs::File::open(args.input_dir.join("dataset.jsonl"))?).lines() {
        let row: Value = serde_json::from_str(&line?)?;
        inspected_through_ms = inspected_through_ms.max(
            row["cutoff_ms"].as_i64().context("missing cutoff clock")?
                + row["horizon_ms"]
                    .as_i64()
                    .context("missing horizon clock")?,
        );
    }
    ensure!(inspected_through_ms != i64::MIN, "empty inspected dataset");
    let candidate = FrozenShockCandidate {
        schema_version: "shock_exhaustion_candidate.v1".into(),
        candidate_id: "btcusdt-exhaustion-absorption-5m-v1".into(),
        symbol: "BTCUSDT".into(),
        feature_protocol: "shock_response_features.v1".into(),
        state_protocol: "shock_state_classifier.v1".into(),
        training_start_ms: start,
        training_end_ms: thresholds.trained_through_ms,
        inspected_through_ms,
        thresholds,
        selected_state: ShockState::ExhaustionAbsorption,
        selected_horizon_ms: 300_000,
        dataset_sha256: report["dataset_sha256"]
            .as_str()
            .context("missing dataset SHA")?
            .into(),
        sources_sha256: sha(&args.input_dir.join("sources.json"))?,
        model_code_sha256,
        calibrated: false,
        actionable: false,
        release_ready: false,
    };
    candidate.validate()?;
    atomic_json::write_pretty_durable_new(&args.output, &candidate)?;
    let reloaded: FrozenShockCandidate = atomic_json::read(&args.output)?;
    reloaded.validate()?;
    Ok(())
}

fn main() -> Result<()> {
    let args = Args::parse();
    let guard = init_process_observability("freeze-shock-candidate")?;
    let module = guard.module(ModuleDescriptor::new(
        "freeze-shock-candidate",
        ObservabilityLayer::Research,
        "freeze_shock_candidate.v1",
        ModuleKind::ResearchTask,
    ));
    module.started();
    let result = freeze(&args);
    match &result {
        Ok(()) => module.health(HealthState::Healthy, "research-only shock candidate frozen"),
        Err(error) => module.health(HealthState::Unavailable, format!("{error:#}")),
    }
    module.stopped();
    result
}
