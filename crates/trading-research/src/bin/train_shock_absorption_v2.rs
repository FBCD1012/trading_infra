//! Fit and freeze the no-division shock absorption V2 candidate.
use anyhow::{Result, ensure};
use clap::Parser;
use serde::Deserialize;
use serde_json::json;
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeSet,
    fs::File,
    io::{BufRead, BufReader},
    path::PathBuf,
};
use trading_infra::{
    observability::{
        HealthState, ModuleDescriptor, ModuleKind, ObservabilityLayer, init_process_observability,
    },
    storage::atomic_json,
};
use trading_research::{
    raw_joint_model::sha,
    shock_absorption_v2::{AbsorptionInput, FrozenAbsorptionCandidateV2},
    shock_response::{HorizonOutcome, TradeShockFeatures},
};

#[derive(Parser)]
struct Args {
    #[arg(long)]
    input_dir: PathBuf,
    #[arg(long)]
    output_dir: PathBuf,
    #[arg(long, default_value_t = 32)]
    minimum_cell_support: usize,
}

#[derive(Deserialize)]
struct DatasetRow {
    cutoff_ms: i64,
    horizon_ms: i64,
    split: String,
    prefix_direction: f64,
    shock: TradeShockFeatures,
    outcome: HorizonOutcome,
}

struct AuditRow {
    split: String,
    input: AbsorptionInput,
    terminal_return_bps: f64,
    prefix_direction: f64,
    prefix_mae_bps: f64,
    prefix_mfe_bps: f64,
}

fn input(row: &DatasetRow) -> AbsorptionInput {
    let short = &row.shock.windows[0];
    AbsorptionInput {
        time_ms: row.cutoff_ms,
        pressure_5s: short.net_pressure_share,
        pressure_15s: row.shock.windows[1].net_pressure_share,
        displacement_5s_bps: short.displacement_bps,
        quote_5s: short.aggressive_buy_quote + short.aggressive_sell_quote,
        path_length_5s_bps: short.path_length_bps,
    }
}

fn main() -> Result<()> {
    let args = Args::parse();
    let obs = init_process_observability("train-shock-absorption-v2")?;
    let module = obs.module(ModuleDescriptor::new(
        "train-shock-absorption-v2",
        ObservabilityLayer::Research,
        "shock_absorption_training.v2",
        ModuleKind::ResearchTask,
    ));
    module.started();
    ensure!(
        !args.output_dir.exists(),
        "immutable V2 output directory already exists"
    );
    let dataset_path = args.input_dir.join("dataset.jsonl");
    let mut rows = Vec::new();
    let mut keys = BTreeSet::new();
    let mut inspected_through_ms = i64::MIN;
    for line in BufReader::new(File::open(&dataset_path)?).lines() {
        let row: DatasetRow = serde_json::from_str(&line?)?;
        inspected_through_ms = inspected_through_ms.max(row.cutoff_ms + row.horizon_ms);
        if row.horizon_ms != 300_000 || row.split == "embargo" {
            continue;
        }
        ensure!(
            keys.insert((row.cutoff_ms, row.split.clone())),
            "duplicate five-minute cutoff row"
        );
        let absorption_input = input(&row);
        rows.push(AuditRow {
            split: row.split,
            input: absorption_input,
            terminal_return_bps: row.outcome.terminal_return_bps,
            prefix_direction: row.prefix_direction,
            prefix_mae_bps: row.outcome.mae_bps,
            prefix_mfe_bps: row.outcome.mfe_bps,
        });
    }
    let training = rows
        .iter()
        .filter(|row| row.split == "train")
        .map(|row| row.input.clone())
        .collect::<Vec<_>>();
    let dataset_sha256 = sha(&dataset_path)?;
    let model_code_sha256 = format!(
        "{:x}",
        Sha256::digest(include_bytes!("../shock_absorption_v2.rs"))
    );
    let candidate = FrozenAbsorptionCandidateV2::fit(
        &training,
        inspected_through_ms,
        args.minimum_cell_support,
        dataset_sha256.clone(),
        model_code_sha256,
    )?;
    let mut metrics = serde_json::Map::new();
    for split in ["train", "validation", "test"] {
        let selected = rows
            .iter()
            .filter(|row| row.split == split)
            .collect::<Vec<_>>();
        let mut triggers = 0usize;
        let mut hits = 0usize;
        let mut signed_returns = 0.0;
        let mut mae = 0.0;
        let mut mfe = 0.0;
        for row in &selected {
            let decision = candidate.audit_historical(&row.input)?;
            if let Some(direction) = decision.predicted_direction {
                triggers += 1;
                hits += usize::from(row.terminal_return_bps * direction > 0.0);
                signed_returns += row.terminal_return_bps * direction;
                let same_as_prefix = direction == row.prefix_direction;
                mae += if same_as_prefix {
                    row.prefix_mae_bps
                } else {
                    row.prefix_mfe_bps
                };
                mfe += if same_as_prefix {
                    row.prefix_mfe_bps
                } else {
                    row.prefix_mae_bps
                };
            }
        }
        metrics.insert(
            split.into(),
            json!({
                "observations": selected.len(),
                "triggers": triggers,
                "trigger_rate": (triggers > 0).then_some(triggers as f64 / selected.len() as f64),
                "direction_hit_rate": (triggers > 0).then_some(hits as f64 / triggers as f64),
                "mean_signed_terminal_return_bps": (triggers > 0).then_some(signed_returns / triggers as f64),
                "mean_mae_bps": (triggers > 0).then_some(mae / triggers as f64),
                "mean_mfe_bps": (triggers > 0).then_some(mfe / triggers as f64)
            }),
        );
    }
    std::fs::create_dir_all(&args.output_dir)?;
    atomic_json::write_pretty_durable_new(&args.output_dir.join("model.json"), &candidate)?;
    atomic_json::write_pretty_durable_new(
        &args.output_dir.join("report.json"),
        &json!({
            "schema_version":"shock_absorption_training_report.v2",
            "dataset_sha256":dataset_sha256,
            "model_sha256":sha(&args.output_dir.join("model.json"))?,
            "thresholds":candidate.thresholds,
            "minimum_cell_support":args.minimum_cell_support,
            "metrics":metrics,
            "calibrated":false,
            "actionable":false,
            "release_ready":false
        }),
    )?;
    module.health(HealthState::Healthy, "V2 candidate trained and frozen");
    module.stopped();
    Ok(())
}
