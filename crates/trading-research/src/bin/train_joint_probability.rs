use std::{
    env, fs,
    io::{self, Write},
    path::PathBuf,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::{Duration, Instant},
};

use anyhow::{Context, ensure};
use trading_infra::observability::{
    HealthState, ModuleDescriptor, ModuleKind, ObservabilityLayer, init_process_observability,
};
use trading_research::{
    ten_minute_joint_probability::{
        JointProbabilityTrainingConfig, JointProbabilityTrainingProgress,
        format_joint_training_progress, train_joint_probability_walk_forward_with_progress,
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
    let observability = init_process_observability("train-joint-probability")?;
    let training_module = observability.module(ModuleDescriptor::new(
        "joint-probability-training",
        ObservabilityLayer::Research,
        env!("CARGO_PKG_VERSION"),
        ModuleKind::ResearchTask,
    ));
    training_module.health(HealthState::Healthy, "training inputs parsed");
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
    let current = Arc::new(Mutex::new(JointProbabilityTrainingProgress::new(
        0,
        6,
        "准备训练",
    )));
    let running = Arc::new(AtomicBool::new(true));
    let heartbeat_current = Arc::clone(&current);
    let heartbeat_running = Arc::clone(&running);
    let heartbeat = thread::spawn(move || {
        while heartbeat_running.load(Ordering::Relaxed) {
            let progress = heartbeat_current.lock().expect("progress lock").clone();
            print!(
                "\r{}",
                format_joint_training_progress(&progress, started.elapsed().as_secs())
            );
            let _ = io::stdout().flush();
            thread::sleep(Duration::from_secs(1));
        }
    });
    let result = train_joint_probability_walk_forward_with_progress(
        &dataset,
        &JointProbabilityTrainingConfig::default(),
        |progress| {
            *current.lock().expect("progress lock") = progress;
        },
    );
    running.store(false, Ordering::Relaxed);
    heartbeat.join().expect("progress heartbeat thread");
    println!();
    let output = result?;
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
