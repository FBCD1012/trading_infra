use std::{
    env, fs,
    io::{self, Write},
    path::PathBuf,
    time::Instant,
};

use anyhow::{Context, ensure};
use trading_research::{
    ten_minute_joint_probability::{
        JointProbabilityTrainingConfig, train_joint_probability_walk_forward_with_progress,
    },
    ten_minute_path_risk_v2::load_path_risk_v2_historical_dataset,
};

fn main() -> anyhow::Result<()> {
    let mut dataset = None;
    let mut manifest = None;
    let mut output_dir = None;
    let mut args = env::args().skip(1);
    while let Some(argument) = args.next() {
        let target = match argument.as_str() {
            "--dataset" => &mut dataset,
            "--manifest" => &mut manifest,
            "--output-dir" => &mut output_dir,
            "-h" | "--help" => {
                println!(
                    "Usage: train_joint_probability --dataset PATH --manifest PATH --output-dir PATH"
                );
                return Ok(());
            }
            _ => anyhow::bail!("unknown option: {argument}"),
        };
        *target = Some(PathBuf::from(
            args.next().context("option value is missing")?,
        ));
    }
    let dataset_path = dataset.context("--dataset is required")?;
    let manifest_path = manifest.context("--manifest is required")?;
    let output_dir = output_dir.context("--output-dir is required")?;
    ensure!(
        !output_dir.exists(),
        "output directory already exists: {}",
        output_dir.display()
    );
    let dataset = load_path_risk_v2_historical_dataset(&dataset_path, &manifest_path)?;
    println!(
        "[训练] 联合 M2/M3 + PathRisk · 历史窗口={} · 严格时间折",
        dataset.independent_windows
    );
    let started = Instant::now();
    let output = train_joint_probability_walk_forward_with_progress(
        &dataset,
        &JointProbabilityTrainingConfig::default(),
        |progress| {
            let filled = (progress.fraction() * 24.0).round() as usize;
            let bar = format!("{}{}", "#".repeat(filled), "-".repeat(24 - filled));
            print!(
                "\r[训练] [{bar}] {:>3.0}% · {} · 已耗时={}s",
                progress.fraction() * 100.0,
                progress.render(),
                started.elapsed().as_secs(),
            );
            let _ = io::stdout().flush();
        },
    )?;
    println!();
    fs::create_dir_all(&output_dir)?;
    fs::write(
        output_dir.join("joint_probability_artifact_v1.json"),
        serde_json::to_vec_pretty(&output.artifact)?,
    )?;
    fs::write(
        output_dir.join("joint_probability_training_report_v1.json"),
        serde_json::to_vec_pretty(&output.report)?,
    )?;
    fs::write(
        output_dir.join("joint_probability_historical_rows_v1.json"),
        serde_json::to_vec_pretty(&output.historical_rows)?,
    )?;
    println!(
        "[完成] 联合概率候选 · 留出 Brier={:.6} · LogLoss={:.6} · 阻断={}",
        output.report.holdout_metrics.brier,
        output.report.holdout_metrics.log_loss,
        output.report.blockers.join("|")
    );
    Ok(())
}
