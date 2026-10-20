//! Offline audit/training only; never opens a market connection or changes OOS.
use anyhow::{Context, Result, ensure};
use clap::{Parser, Subcommand};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{fs, path::PathBuf};
use trading_infra::storage::atomic_json;

#[derive(Parser)]
struct Args {
    #[command(subcommand)]
    command: Command,
}
#[derive(Subcommand)]
enum Command {
    Audit {
        #[arg(long)]
        dataset: PathBuf,
        #[arg(long)]
        lifecycle_root: PathBuf,
        #[arg(long)]
        output: PathBuf,
    },
    Train {
        #[arg(long)]
        dataset: PathBuf,
        #[arg(long)]
        output: PathBuf,
    },
}
fn main() -> Result<()> {
    let args = Args::parse();
    let (dataset, output) = match &args.command {
        Command::Audit {
            dataset, output, ..
        }
        | Command::Train { dataset, output } => (dataset, output),
    };
    ensure!(!output.exists(), "IMMUTABLE_OUTPUT_EXISTS");
    let bytes = fs::read(dataset)?;
    let hash = format!("{:x}", Sha256::digest(&bytes));
    fs::create_dir_all(output.parent().context("OUTPUT_PARENT")?)?;
    fs::create_dir(output)?;
    atomic_json::write_pretty_durable_new(
        &output.join("execution.json"),
        &json!({"started_at":chrono::Utc::now(),"dataset":dataset,"dataset_sha256":hash,"arguments":std::env::args().collect::<Vec<_>>(),"research_only":true,"live_process_changes":false}),
    )?;
    // Parsing errors belong in the same immutable failure record as fit errors.
    let result: Result<Value> = (|| match &args.command {
        Command::Audit { lifecycle_root, .. } => {
            let rows: Vec<Value> = serde_json::from_slice(&bytes)?;
            let starts = rows
                .iter()
                .map(|r| {
                    r["input"]["window_start_ms"]
                        .as_i64()
                        .context("BASE_WINDOW_ID")
                })
                .collect::<Result<Vec<_>>>()?;
            trading_research::dynamic_wall_audit::audit(lifecycle_root, &starts)
        }
        Command::Train { .. } => {
            let rows: Vec<trading_research::dynamic_wall_training::TrainingRow> =
                serde_json::from_slice(&bytes)?;
            trading_research::dynamic_wall_training::fit_evaluate(&rows)
        }
    })();
    match result {
        Ok(report) => {
            atomic_json::write_pretty_durable_new(&output.join("report.json"), &report)?;
            println!("[完成] 离线研究输出 {} · 未发布实时模型", output.display());
            Ok(())
        }
        Err(e) => {
            atomic_json::write_pretty_durable_new(
                &output.join("failure.json"),
                &json!({"status":"BLOCKED","reason":format!("{e:#}"),"metrics":null,"release_approved":false}),
            )?;
            Err(e)
        }
    }
}
