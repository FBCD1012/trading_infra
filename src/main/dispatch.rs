use anyhow::Context;
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    ffi::OsString,
    fs::{self, File, OpenOptions},
    io::{BufRead, BufReader, Write},
    path::{Component, Path, PathBuf},
    process::Command as ProcessCommand,
    sync::atomic::{AtomicU64, Ordering},
    time::Instant,
};
use trading_system::{
    alpha::M0ModelKind,
    app,
    archive::{self, ArchiveOptions},
    backtest::{self, BacktestEntryMode},
    config::Config,
    crowd_entry::{
        self,
        joint_path_model::{CrowdEntryJointPathArtifactV1, JointPathCalibrationStateV1},
        joint_path_monte_carlo::JointPathSimulationConfig,
    },
    daily_report,
    event_contract::SETTLEMENT_HORIZON_MINUTES,
    features::{poly_two_leg_time::SamplePhase, ten_minute_m0_probability::M0InternalFeature},
    governance::{self, GovernanceThresholds},
    liquidity::runtime,
    ops_report, optimization, replay,
    research::{
        alpha_context, cross_market_fusion_state, cross_market_fusion_training,
        cross_market_probability, crowd_entry_dual_shadow,
        crowd_entry_joint_path::{
            dataset::build_joint_frame_dataset,
            report::{
                ArtifactAcceptanceConfigV1, JointPathReportProvenanceV1, JointPathTrainingReportV1,
            },
            training::{
                JOINT_PATH_TRAINING_FEATURE_NAMES_V2, JointPathTrainingConfigV1,
                V5ComparisonSampleV1, train_joint_path_candidate,
            },
            walk_forward::PurgedWalkForwardConfigV1,
        },
        microstructure_asof_reversal, microstructure_edge, microstructure_freeze,
        poly_two_leg_report,
        ten_minute_candidates::{
            calibration::MarketSession, features as candidate_features, state as candidate_state,
        },
        ten_minute_m0_dataset, ten_minute_m0_lead5m, ten_minute_m0_lead5m_oos,
        ten_minute_m0_probability, ten_minute_m0_validation, ten_minute_m2, ten_minute_m4,
        ten_minute_path_risk, ten_minute_pricing, three_state_backtest,
    },
    risk_report, ruleset,
    settlement::{
        SettlementMaintenance, SqliteSettlementStore, archive_kernel_legacy_pending_files,
        format_trace, known_legacy_pending_files, load_health, load_trace,
    },
    slo,
    strategy::liquidity_link::StrategyLiquidityLink,
};

use super::cli::*;

static JOINT_PATH_TEMPORARY_SEQUENCE: AtomicU64 = AtomicU64::new(0);

pub(super) fn load_required_config(path: &str) -> anyhow::Result<Config> {
    Config::load(path).with_context(|| format!("failed to load config {path}"))
}

fn build_crowd_entry_joint_path(
    states: &Path,
    markouts: &Path,
    v5_samples: &Path,
    candidate_artifact: &Path,
    promoted_artifact: &Path,
    report_path: &Path,
    paths: usize,
) -> anyhow::Result<()> {
    let build_started = Instant::now();
    validate_joint_path_build_paths(
        states,
        markouts,
        v5_samples,
        candidate_artifact,
        promoted_artifact,
        report_path,
    )?;
    let dataset = build_joint_frame_dataset(states, markouts)?;
    anyhow::ensure!(
        !dataset.samples.is_empty(),
        "joint-path dataset contains no eligible frames: input_state_rows={} input_markout_rows={} missing_depth_behavior_rows={} non_periodic_state_rows={} invalid_quality_state_rows={} missing_target_rows={} late_target_rows={} broken_sequences={}",
        dataset.summary.input_state_rows,
        dataset.summary.input_markout_rows,
        dataset.summary.missing_depth_behavior_rows,
        dataset.summary.non_periodic_state_rows,
        dataset.summary.invalid_quality_state_rows,
        dataset.summary.missing_target_rows,
        dataset.summary.late_target_rows,
        dataset.summary.broken_sequences,
    );
    let v5_comparison_samples = load_v5_comparison_samples(v5_samples)?;
    let now_ms = chrono::Utc::now().timestamp_millis();
    anyhow::ensure!(paths > 0, "joint-path paths must be positive");
    let simulation = JointPathSimulationConfig {
        paths,
        ..JointPathSimulationConfig::default()
    };
    let mut output = train_joint_path_candidate(
        &dataset,
        &v5_comparison_samples,
        JointPathTrainingConfigV1 {
            walk_forward: PurgedWalkForwardConfigV1 {
                fold_count: 4,
                purge_ms: 600_000,
                max_block_ms: 60_000,
                min_training_samples: 100,
                min_validation_samples: 50,
            },
            simulation,
            block_steps: 12,
            feature_names: JOINT_PATH_TRAINING_FEATURE_NAMES_V2
                .iter()
                .map(|name| (*name).to_owned())
                .collect(),
            min_effective_neighbors: 8.0,
            min_valid_paths: (simulation.paths * 9 / 10).max(1),
            min_calibration_samples: 200,
            artifact_validity_ms: 7 * 86_400_000,
            acceptance: ArtifactAcceptanceConfigV1 {
                min_folds: 4,
                min_scored_samples: 200,
                material_improvement: 0.001,
            },
            seed: 0x4352_4f57_4456_3601,
            built_at_ms: now_ms,
        },
    )?;
    if paths < 20_000 {
        output.artifact.calibration.state = JointPathCalibrationStateV1::Rejected;
        output.artifact.calibration.accepted_reason = None;
        output.artifact.calibration.blockers.push(format!(
            "simulation path budget {paths} is below the 20,000-path promotion minimum"
        ));
        output.report.calibration = output.artifact.calibration.clone();
    }
    output.report.provenance = Some(collect_joint_path_provenance(
        states,
        markouts,
        v5_samples,
        &output.artifact,
        build_started.elapsed().as_millis() as u64,
    )?);
    validate_joint_path_publication(&output.artifact, &output.report)?;
    write_joint_path_json_atomic(candidate_artifact, &output.artifact)?;
    write_joint_path_json_atomic(report_path, &output.report)?;
    print_joint_path_artifact(&output.artifact);
    println!("candidate:  {}", candidate_artifact.display());
    println!("report:     {}", report_path.display());
    if output.artifact.calibration.state == JointPathCalibrationStateV1::Accepted {
        output.artifact.validate_for_runtime(now_ms)?;
        write_joint_path_json_atomic(promoted_artifact, &output.artifact)?;
        println!("promoted:   {}", promoted_artifact.display());
    } else {
        println!("promoted:   unchanged (candidate was not accepted)");
    }
    Ok(())
}

fn collect_joint_path_provenance(
    states: &Path,
    markouts: &Path,
    v5_samples: &Path,
    artifact: &CrowdEntryJointPathArtifactV1,
    wall_time_ms: u64,
) -> anyhow::Result<JointPathReportProvenanceV1> {
    let source_sha256 = [
        ("states", states),
        ("markouts", markouts),
        ("v5_samples", v5_samples),
    ]
    .into_iter()
    .map(|(label, path)| {
        Ok((
            label.to_owned(),
            format!("sha256:{}", sha256_bytes(&fs::read(path)?)),
        ))
    })
    .collect::<anyhow::Result<BTreeMap<_, _>>>()?;
    let mut candidate_bytes = serde_json::to_vec_pretty(artifact)?;
    candidate_bytes.push(b'\n');
    let git_output = ProcessCommand::new("git")
        .args(["rev-parse", "HEAD"])
        .output()
        .context("failed to obtain git commit for joint-path report")?;
    anyhow::ensure!(
        git_output.status.success(),
        "git rev-parse HEAD failed while recording joint-path provenance"
    );
    let git_commit = String::from_utf8(git_output.stdout)?.trim().to_owned();
    anyhow::ensure!(!git_commit.is_empty(), "joint-path git commit is empty");
    let command = std::env::args_os()
        .map(|arg| arg.to_string_lossy().into_owned())
        .collect::<Vec<_>>()
        .join(" ");
    Ok(JointPathReportProvenanceV1 {
        command,
        wall_time_ms,
        candidate_artifact_sha256: format!("sha256:{}", sha256_bytes(&candidate_bytes)),
        source_sha256,
        git_commit,
    })
}

fn sha256_bytes(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

fn validate_crowd_entry_joint_path_artifact(path: &Path) -> anyhow::Result<()> {
    let bytes = fs::read(path)
        .with_context(|| format!("failed to read joint-path artifact {}", path.display()))?;
    let artifact: CrowdEntryJointPathArtifactV1 = serde_json::from_slice(&bytes)
        .with_context(|| format!("failed to parse joint-path artifact {}", path.display()))?;
    artifact.validate_structure()?;
    print_joint_path_artifact(&artifact);
    artifact.validate_for_runtime(chrono::Utc::now().timestamp_millis())?;
    Ok(())
}

fn print_joint_path_artifact(artifact: &CrowdEntryJointPathArtifactV1) {
    let metrics = &artifact.validation;
    println!("Crowd Entry joint-path artifact");
    println!("version:    {}", artifact.protocol_version);
    println!("artifact:   {}", artifact.artifact_id);
    println!("protocol:   {}", artifact.protocol_hash);
    println!("cutoff_ms:  {}", artifact.training_cutoff_ms);
    println!("folds:      {}", metrics.fold_count);
    println!("samples:    {}", metrics.scored_sample_count);
    println!(
        "Brier:     raw={} calibrated={} v5={}",
        format_metric(metrics.raw_brier),
        format_metric(metrics.calibrated_brier),
        format_metric(metrics.v5_brier)
    );
    println!(
        "log loss:  raw={} calibrated={} v5={}",
        format_metric(metrics.raw_log_loss),
        format_metric(metrics.calibrated_log_loss),
        format_metric(metrics.v5_log_loss)
    );
    println!(
        "acceptance: {}",
        match artifact.calibration.state {
            JointPathCalibrationStateV1::Accepted => "accepted",
            JointPathCalibrationStateV1::Rejected => "rejected",
            JointPathCalibrationStateV1::InsufficientData => "insufficient_data",
        }
    );
    for blocker in &artifact.calibration.blockers {
        println!("blocker:    {blocker}");
    }
}

fn format_metric(value: Option<f64>) -> String {
    value
        .map(|value| format!("{value:.6}"))
        .unwrap_or_else(|| "unavailable".to_owned())
}

fn print_lead5m_training_result(
    lead: &ten_minute_m0_lead5m::Lead5mTrainingResultV1,
    model_path: &Path,
    audit_path: &Path,
) {
    println!(
        "[Lead5m训练] 数据集={} · 核心={} · core_sha256={} · 配对选择={} · 历史留出={}",
        lead.audit.dataset_id,
        lead.audit.core_dataset_id,
        lead.audit.core_csv_sha256,
        lead.audit.paired_selection_events,
        lead.audit.paired_historical_holdout_events,
    );
    for (name, metrics) in &lead.audit.selection_benchmarks {
        println!(
            "  - {name}: 样本={} · Brier={:.6} · LogLoss={:.6} · AUC={} · 高置信错={}/{}",
            metrics.events,
            metrics.brier,
            metrics.log_loss,
            metrics
                .auc
                .map_or_else(|| "不可用".to_string(), |value| format!("{value:.6}")),
            metrics.high_confidence_wrong_rate.map_or_else(
                || "不可用".to_string(),
                |value| format!("{:.2}%", value * 100.0)
            ),
            metrics.high_confidence_events,
        );
    }
    let selected = lead.audit.candidate_audits.iter().find(|candidate| {
        candidate.model_version.as_deref() == lead.audit.selected_model_version.as_deref()
    });
    println!(
        "[Lead5m校准] OOF={} · Platt斜率={}",
        selected.map_or(0, |candidate| candidate.oof_events),
        selected
            .and_then(|candidate| candidate.platt_slope)
            .map_or_else(|| "不可用".to_string(), |value| format!("{value:.6}")),
    );
    if lead.audit.promoted {
        println!("[Lead5m状态] 候选通过历史选择门禁 · 研究模型，未接入 Paper/Live");
        println!("Lead5m模型: {}", model_path.display());
    } else {
        println!(
            "[Lead5m状态] 候选拒绝 · {} · 未创建或替换模型 · 研究模型，未接入 Paper/Live",
            lead.audit.blockers.join(";")
        );
    }
    println!("Lead5m审计: {}", audit_path.display());
}

fn validate_joint_path_publication(
    artifact: &CrowdEntryJointPathArtifactV1,
    report: &JointPathTrainingReportV1,
) -> anyhow::Result<()> {
    artifact.validate_structure()?;
    anyhow::ensure!(
        artifact.protocol_hash == report.protocol_hash,
        "joint-path artifact/report protocol mismatch"
    );
    anyhow::ensure!(
        artifact.validation.fold_count == report.validation.fold_count
            && artifact.validation.scored_sample_count == report.validation.scored_sample_count,
        "joint-path artifact/report validation mismatch"
    );
    anyhow::ensure!(
        artifact.calibration.state == report.calibration.state
            && artifact.calibration.blockers == report.calibration.blockers,
        "joint-path artifact/report acceptance mismatch"
    );
    let artifact_round_trip: CrowdEntryJointPathArtifactV1 =
        serde_json::from_slice(&serde_json::to_vec(artifact)?)?;
    artifact_round_trip.validate_structure()?;
    let report_round_trip: JointPathTrainingReportV1 =
        serde_json::from_slice(&serde_json::to_vec(report)?)?;
    anyhow::ensure!(
        report_round_trip.protocol_hash == artifact.protocol_hash,
        "joint-path report round trip changed protocol"
    );
    Ok(())
}

fn validate_joint_path_build_paths(
    states: &Path,
    markouts: &Path,
    v5_samples: &Path,
    candidate_artifact: &Path,
    promoted_artifact: &Path,
    report: &Path,
) -> anyhow::Result<()> {
    for (label, input) in [
        ("states", states),
        ("markouts", markouts),
        ("v5 samples", v5_samples),
    ] {
        anyhow::ensure!(
            input.is_file(),
            "joint-path {label} file does not exist: {}",
            input.display()
        );
    }
    let paths = [
        ("states", states),
        ("markouts", markouts),
        ("v5 samples", v5_samples),
        ("candidate artifact", candidate_artifact),
        ("promoted artifact", promoted_artifact),
        ("report", report),
    ];
    for left_index in 0..paths.len() {
        for right_index in left_index + 1..paths.len() {
            let (left_label, left) = paths[left_index];
            let (right_label, right) = paths[right_index];
            anyhow::ensure!(
                !research_paths_refer_same_location(left, right)?,
                "joint-path {left_label} and {right_label} resolve to the same location"
            );
        }
    }
    Ok(())
}

fn load_v5_comparison_samples(path: &Path) -> anyhow::Result<Vec<V5ComparisonSampleV1>> {
    let file = File::open(path).with_context(|| format!("failed to open {}", path.display()))?;
    let mut lines = BufReader::new(file).lines();
    let header = lines
        .next()
        .transpose()?
        .ok_or_else(|| anyhow::anyhow!("empty v5 sample csv {}", path.display()))?;
    let indexes = split_joint_path_csv_line(&header)
        .into_iter()
        .enumerate()
        .map(|(index, name)| (name, index))
        .collect::<BTreeMap<_, _>>();
    let index = |name: &str| {
        indexes
            .get(name)
            .copied()
            .with_context(|| format!("missing v5 csv column {name}"))
    };
    let signal_index = index("signal_ts_ms")?;
    let target_index = index("target_ts_ms")?;
    let probability_index = indexes
        .get("final_p_up")
        .or_else(|| indexes.get("raw_p_up"))
        .or_else(|| indexes.get("p_up"))
        .copied()
        .context("missing v5 csv probability column final_p_up/raw_p_up/p_up")?;
    let event_up_index = indexes.get("event_up").copied();
    let event_direction_index = indexes.get("event_direction").copied();
    anyhow::ensure!(
        event_up_index.is_some() || event_direction_index.is_some(),
        "missing v5 csv outcome column event_up/event_direction"
    );
    let timely_index = indexes.get("timely").copied();
    let mut samples = Vec::new();
    let mut seen = BTreeSet::new();
    for (line_index, line) in lines.enumerate() {
        let line_number = line_index + 2;
        let line =
            line.with_context(|| format!("failed to read {} line {line_number}", path.display()))?;
        if line.trim().is_empty() {
            continue;
        }
        let fields = split_joint_path_csv_line(&line);
        let field = |index: usize| {
            fields
                .get(index)
                .map(String::as_str)
                .with_context(|| format!("missing field in {} line {line_number}", path.display()))
        };
        if let Some(index) = timely_index {
            let timely = parse_joint_path_bool(field(index)?).with_context(|| {
                format!(
                    "invalid timely value in {} line {line_number}",
                    path.display()
                )
            })?;
            if !timely {
                continue;
            }
        }
        let signal_ts_ms: i64 = field(signal_index)?.parse()?;
        let target_ts_ms: i64 = field(target_index)?.parse()?;
        let p_up: f64 = field(probability_index)?.parse()?;
        let event_up = if let Some(event_index) = event_up_index {
            Some(parse_joint_path_bool(field(event_index)?).with_context(|| {
                format!(
                    "invalid event_up value in {} line {line_number}",
                    path.display()
                )
            })?)
        } else {
            match field(event_direction_index.expect("checked above"))?
                .trim()
                .to_ascii_lowercase()
                .as_str()
            {
                "up" => Some(true),
                "down" => Some(false),
                "flat" | "tie" => None,
                value => anyhow::bail!(
                    "invalid event_direction value `{value}` in {} line {line_number}",
                    path.display()
                ),
            }
        };
        let Some(event_up) = event_up else {
            continue;
        };
        anyhow::ensure!(
            target_ts_ms - signal_ts_ms == 600_000,
            "v5 sample line {line_number} is not a ten-minute target"
        );
        anyhow::ensure!(
            p_up.is_finite() && (0.0..=1.0).contains(&p_up),
            "v5 sample line {line_number} has invalid probability"
        );
        anyhow::ensure!(
            seen.insert((signal_ts_ms, target_ts_ms)),
            "duplicate v5 comparison timestamp at line {line_number}"
        );
        samples.push(V5ComparisonSampleV1 {
            signal_ts_ms,
            target_ts_ms,
            p_up,
            event_up,
        });
    }
    Ok(samples)
}

fn parse_joint_path_bool(value: &str) -> anyhow::Result<bool> {
    match value.trim().to_ascii_lowercase().as_str() {
        "true" | "1" => Ok(true),
        "false" | "0" => Ok(false),
        _ => anyhow::bail!("expected true/false/1/0, got `{value}`"),
    }
}

fn split_joint_path_csv_line(line: &str) -> Vec<String> {
    let mut fields = Vec::new();
    let mut current = String::new();
    let mut chars = line.chars().peekable();
    let mut in_quotes = false;
    while let Some(character) = chars.next() {
        match character {
            '"' if in_quotes && chars.peek() == Some(&'"') => {
                current.push('"');
                chars.next();
            }
            '"' => in_quotes = !in_quotes,
            ',' if !in_quotes => {
                fields.push(current);
                current = String::new();
            }
            _ => current.push(character),
        }
    }
    fields.push(current);
    fields
}

fn write_joint_path_json_atomic<T: serde::Serialize + ?Sized>(
    path: &Path,
    value: &T,
) -> anyhow::Result<()> {
    if let Some(parent) = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
    {
        fs::create_dir_all(parent)
            .with_context(|| format!("failed to create {}", parent.display()))?;
    }
    let file_name = path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("joint-path.json");
    let mut temporary = None;
    for _ in 0..16 {
        let sequence = JOINT_PATH_TEMPORARY_SEQUENCE.fetch_add(1, Ordering::Relaxed);
        let candidate = path.with_file_name(format!(
            ".{file_name}.tmp.{}.{}",
            std::process::id(),
            sequence
        ));
        match OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&candidate)
        {
            Ok(file) => {
                temporary = Some((candidate, file));
                break;
            }
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(error) => {
                return Err(error)
                    .with_context(|| format!("failed to create {}", candidate.display()));
            }
        }
    }
    let (temporary_path, mut file) = temporary.with_context(|| {
        format!(
            "failed to allocate temporary file beside {}",
            path.display()
        )
    })?;
    let result = (|| -> anyhow::Result<()> {
        let mut bytes = serde_json::to_vec_pretty(value)?;
        bytes.push(b'\n');
        file.write_all(&bytes)?;
        file.sync_all()?;
        drop(file);
        fs::rename(&temporary_path, path).with_context(|| {
            format!(
                "failed to replace {} with {}",
                path.display(),
                temporary_path.display()
            )
        })?;
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temporary_path);
    }
    result
}

fn parse_horizons(raw: &str) -> anyhow::Result<Vec<u64>> {
    let horizons = raw
        .split(',')
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(|value| {
            value
                .parse::<u64>()
                .with_context(|| format!("invalid horizon `{value}`"))
        })
        .collect::<anyhow::Result<Vec<_>>>()?;
    anyhow::ensure!(!horizons.is_empty(), "at least one horizon is required");
    Ok(horizons)
}

fn dispatch_ten_minute_m2(command: TenMinuteM2Command) -> anyhow::Result<()> {
    match command {
        TenMinuteM2Command::Dataset {
            markouts,
            microstructure,
            output,
            max_markout_lag_ms,
            max_snapshot_age_ms,
        } => {
            anyhow::ensure!(
                output != markouts && output != microstructure,
                "M2 output path must differ from every input path"
            );
            let dataset = ten_minute_m2::build_m2_dataset(
                &markouts,
                &microstructure,
                &ten_minute_m2::M2DatasetConfig {
                    max_markout_lag_ms,
                    max_snapshot_age_ms,
                    ..ten_minute_m2::M2DatasetConfig::default()
                },
            )?;
            ten_minute_m2::persist_m2_dataset_atomic(&output, &dataset)?;
            println!("M2 数据集 · 历史发现回放 · 不可执行");
            println!(
                "事件={} · 有效事件={} · 行={} · 重复={}",
                dataset.manifest.independent_events,
                dataset.manifest.scored_events,
                dataset.rows.len(),
                dataset.manifest.duplicate_markout_rows
            );
            println!("输出 {}", output.display());
        }
        TenMinuteM2Command::Train {
            dataset,
            output_dir,
            min_events,
            seed,
        } => {
            anyhow::ensure!(
                dataset != output_dir,
                "M2 dataset and output directory must differ"
            );
            let dataset_value = ten_minute_m2::load_m2_dataset(&dataset)?;
            let config = ten_minute_m2::M2TrainingConfig {
                min_events,
                seed,
                ..ten_minute_m2::M2TrainingConfig::default()
            };
            let protocol_hash = format!(
                "{}:{}:{}",
                dataset_value.manifest.schema_version,
                dataset_value.manifest.markout_source.sha256,
                dataset_value.manifest.microstructure_source.sha256
            );
            let mut reports = Vec::new();
            for candidate in ten_minute_m2::M2Candidate::ALL {
                let output = ten_minute_m2::train_m2_candidate(
                    &dataset_value.rows,
                    candidate,
                    &protocol_hash,
                    &config,
                )?;
                let model_path = output_dir.join(format!("{}.json", candidate.name()));
                ten_minute_m2::persist_m2_model_atomic(&model_path, &output.model)?;
                reports.push(output.report);
            }
            let report_path = output_dir.join("training_report.json");
            ten_minute_m2::persist_m2_report_atomic(&report_path, &reports)?;
            println!("M2 模型训练 · 历史发现回放 · 不可执行");
            for report in &reports {
                println!(
                    "{} · WF事件={} · Brier={:.6} · LogLoss={:.6} · AUC={:.6} · 状态={:?}",
                    report.candidate.name(),
                    report.walk_forward_metrics.events,
                    report.walk_forward_metrics.brier,
                    report.walk_forward_metrics.log_loss,
                    report.walk_forward_metrics.auc,
                    report.state
                );
            }
            println!("报告 {}", report_path.display());
        }
        TenMinuteM2Command::Validate { model } => {
            let model_value = ten_minute_m2::load_m2_model(&model)?;
            println!("M2 模型验证 · 不可执行");
            println!(
                "候选={} · 训练事件={} · 截止={} · 状态={:?}",
                model_value.candidate.name(),
                model_value.training_summary.independent_events,
                model_value.trained_through_ms,
                model_value.state
            );
            println!("阻断={}", model_value.blockers.join(","));
        }
        TenMinuteM2Command::Status { output_dir } => {
            let report_path = output_dir.join("training_report.json");
            let bytes = fs::read(&report_path)
                .with_context(|| format!("failed to read {}", report_path.display()))?;
            let reports: Vec<ten_minute_m2::M2CandidateTrainingReport> =
                serde_json::from_slice(&bytes).context("invalid M2 training report")?;
            println!("M2 研究状态 · 历史发现回放 · 正式OOS=0 · 不可执行");
            for report in reports {
                println!(
                    "{} · 样本={} · Brier={:.6} · AUC={:.6} · 阻断={}",
                    report.candidate.name(),
                    report.walk_forward_metrics.events,
                    report.walk_forward_metrics.brier,
                    report.walk_forward_metrics.auc,
                    report.blockers.join(",")
                );
            }
        }
        TenMinuteM2Command::Oos { command } => match command {
            TenMinuteM2OosCommand::Init {
                markouts,
                microstructure,
                models_dir,
                output_dir,
            } => {
                anyhow::ensure!(markouts.is_file(), "M2 OOS markout source is missing");
                anyhow::ensure!(
                    microstructure.is_file(),
                    "M2 OOS microstructure source is missing"
                );
                let models = ten_minute_m2::M2Candidate::ALL
                    .into_iter()
                    .map(|candidate| {
                        ten_minute_m2::load_m2_model(
                            &models_dir.join(format!("{}.json", candidate.name())),
                        )
                    })
                    .collect::<anyhow::Result<Vec<_>>>()?;
                let identity = ten_minute_m2::build_m2_future_identity(
                    markouts,
                    microstructure,
                    &models,
                    &ten_minute_m2::M2FutureConfig::default(),
                )?;
                let result =
                    ten_minute_m2::initialize_m2_future_oos(&output_dir, &identity, &models)?;
                print_m2_future_status("已初始化", identity.frozen_cutoff_ms, 0, &result.report);
                println!("输出 {}", output_dir.display());
            }
            TenMinuteM2OosCommand::Update { output_dir } => {
                let result = ten_minute_m2::update_m2_future_oos(&output_dir)?;
                print_m2_future_status(
                    "已更新",
                    result.state.identity.frozen_cutoff_ms,
                    result.added_events,
                    &result.report,
                );
            }
            TenMinuteM2OosCommand::Status { output_dir } => {
                let state = ten_minute_m2::load_m2_future_state(&output_dir)?;
                let report = ten_minute_m2::load_m2_future_report(&output_dir)?;
                anyhow::ensure!(
                    report.identity_sha256 == state.identity.identity_sha256,
                    "M2 future OOS state/report identity mismatch"
                );
                print_m2_future_status("状态", state.identity.frozen_cutoff_ms, 0, &report);
            }
        },
        TenMinuteM2Command::Shadow { command } => match command {
            TenMinuteM2ShadowCommand::Update {
                output_dir,
                samples,
            } => {
                anyhow::ensure!(samples.is_file(), "M2 live sample source is missing");
                let result = ten_minute_m2::update_m2_live_shadow(&output_dir, &samples)?;
                print_m2_live_status("已更新", result.appended_rows, &result.state);
            }
            TenMinuteM2ShadowCommand::Status { output_dir } => {
                let state = ten_minute_m2::load_m2_live_state(&output_dir)?;
                print_m2_live_status("状态", 0, &state);
            }
        },
        TenMinuteM2Command::CalibrateV3 { command } => match command {
            TenMinuteM3V3Command::FitV31 {
                source_v2_dir,
                output_dir,
                cutoff_ms,
                min_events,
                outer_initial_training_events,
                outer_fold_events,
                inner_initial_training_events,
                inner_fold_events,
            } => {
                let output = ten_minute_m2::fit_m3_v3_1_from_v2_source(
                    &source_v2_dir,
                    &output_dir,
                    &ten_minute_m2::M3V31NestedConfig {
                        frozen_cutoff_ms: cutoff_ms,
                        min_events,
                        outer_initial_training_events,
                        outer_fold_events,
                        inner_initial_training_events,
                        inner_fold_events,
                        ..ten_minute_m2::M3V31NestedConfig::default()
                    },
                )?;
                let mut selections = BTreeMap::<String, usize>::new();
                for fold in &output.report.folds {
                    *selections
                        .entry(fold.selected_method_name.clone())
                        .or_default() += 1;
                }
                println!("M3-v3.1 校准挑战者 · 嵌套时间OOF · 研究专用 · 不可执行");
                println!(
                    "冻结开发截止={} · 开发事件={} · 外层OOF事件={} · 外层折数={}",
                    output.report.frozen_cutoff_ms,
                    output.report.development_events,
                    output.report.outer_oof_events,
                    output.report.folds.len()
                );
                println!(
                    "原始M3-v2 Brier={:.6} · LogLoss={:.6} · ECE={:.6}",
                    output.report.raw_outer_metrics.brier,
                    output.report.raw_outer_metrics.log_loss,
                    output.report.raw_outer_metrics.ece
                );
                println!(
                    "嵌套挑战者 Brier={:.6} · LogLoss={:.6} · ECE={:.6}",
                    output.report.challenger_outer_metrics.brier,
                    output.report.challenger_outer_metrics.log_loss,
                    output.report.challenger_outer_metrics.ece
                );
                println!(
                    "最终方法={} · 外层选择={}",
                    output.report.selected_final_spec.name(),
                    selections
                        .into_iter()
                        .map(|(method, count)| format!("{method}:{count}"))
                        .collect::<Vec<_>>()
                        .join(" / ")
                );
                println!(
                    "候选={} · 阻断={}",
                    if output.report.accepted {
                        "已接受"
                    } else {
                        "已拒绝"
                    },
                    if output.report.blockers.is_empty() {
                        "无".to_string()
                    } else {
                        output.report.blockers.join(",")
                    }
                );
                println!("输出 {}", output_dir.display());
            }
            TenMinuteM3V3Command::Fit {
                source_v2_dir,
                output_dir,
                cutoff_ms,
                min_events,
                min_training_events,
                fold_events,
            } => {
                let output = ten_minute_m2::fit_m3_v3_from_v2_source(
                    &source_v2_dir,
                    &output_dir,
                    &ten_minute_m2::M3V3FitConfig {
                        frozen_cutoff_ms: cutoff_ms,
                        min_events,
                        min_training_events,
                        fold_events,
                        ..ten_minute_m2::M3V3FitConfig::default()
                    },
                )?;
                println!("M3-v3 校准 · 历史时间序列OOF · 研究专用 · 不可执行");
                println!(
                    "冻结开发截止={} · 开发事件={} · OOF事件={} · 折数={}",
                    output.report.frozen_cutoff_ms,
                    output.report.development_events,
                    output.report.oof_events,
                    output.report.folds.len()
                );
                println!(
                    "原始M3-v2 Brier={:.6} · LogLoss={:.6}",
                    output.report.raw_oof_metrics.brier, output.report.raw_oof_metrics.log_loss
                );
                println!(
                    "校准M3-v3 Brier={:.6} · LogLoss={:.6} · 截距={:.6} · 斜率={:.6}",
                    output.report.calibrated_oof_metrics.brier,
                    output.report.calibrated_oof_metrics.log_loss,
                    output.report.final_parameters.intercept,
                    output.report.final_parameters.slope
                );
                println!(
                    "候选={} · 阻断={}",
                    if output.report.accepted {
                        "已接受"
                    } else {
                        "已拒绝"
                    },
                    if output.report.blockers.is_empty() {
                        "无".to_string()
                    } else {
                        output.report.blockers.join(",")
                    }
                );
                println!("输出 {}", output_dir.display());
            }
            TenMinuteM3V3Command::Init {
                candidate_dir,
                source_v2_dir,
                output_dir,
            } => {
                let result = ten_minute_m2::initialize_m3_v3_future_oos(
                    &candidate_dir,
                    &source_v2_dir,
                    &output_dir,
                    &ten_minute_m2::M3V3FutureRequirements::default(),
                )?;
                print_m3_v3_future_status("已初始化", 0, &result.state, &result.report);
                println!("输出 {}", output_dir.display());
            }
            TenMinuteM3V3Command::Update { output_dir } => {
                let result = ten_minute_m2::update_m3_v3_future_oos(&output_dir)?;
                print_m3_v3_future_status(
                    "已更新",
                    result.added_events,
                    &result.state,
                    &result.report,
                );
            }
            TenMinuteM3V3Command::Status { output_dir } => {
                let state = ten_minute_m2::load_m3_v3_future_state(&output_dir)?;
                let report = ten_minute_m2::load_m3_v3_future_report(&output_dir)?;
                anyhow::ensure!(
                    state.identity.identity_sha256 == report.identity_sha256,
                    "M3 v3 future state/report identity mismatch"
                );
                print_m3_v3_future_status("状态", 0, &state, &report);
            }
        },
    }
    Ok(())
}

fn dispatch_ten_minute_m4(command: TenMinuteM4Command) -> anyhow::Result<()> {
    match command {
        TenMinuteM4Command::Oos { command } => match command {
            TenMinuteM4OosCommand::Init {
                source_dir,
                model,
                output_dir,
            } => {
                let identity =
                    ten_minute_m4::initialize_m4_future_oos(&source_dir, &model, &output_dir)?;
                let state = ten_minute_m4::load_m4_future_state(&output_dir)?;
                let report = ten_minute_m4::load_m4_future_report(&output_dir)?;
                print_m4_future_oos_status(&identity, &state, &report, 0, 0, &output_dir);
            }
            TenMinuteM4OosCommand::Update { output_dir } => {
                let result = ten_minute_m4::update_m4_future_oos(&output_dir)?;
                let identity = ten_minute_m4::load_m4_future_identity(&output_dir)?;
                print_m4_future_oos_status(
                    &identity,
                    &result.state,
                    &result.report,
                    result.added_predictions,
                    result.newly_settled,
                    &output_dir,
                );
            }
            TenMinuteM4OosCommand::Status { output_dir } => {
                let identity = ten_minute_m4::load_m4_future_identity(&output_dir)?;
                let state = ten_minute_m4::load_m4_future_state(&output_dir)?;
                let report = ten_minute_m4::load_m4_future_report(&output_dir)?;
                anyhow::ensure!(
                    state.identity_sha256 == identity.identity_sha256
                        && report.identity_sha256 == identity.identity_sha256,
                    "M4 future OOS identity/state/report mismatch"
                );
                print_m4_future_oos_status(&identity, &state, &report, 0, 0, &output_dir);
            }
        },
        TenMinuteM4Command::Recover {
            markouts,
            microstructure,
            future_oos_events,
            m2_models_dir,
            output_dir,
        } => {
            let frozen_models = ten_minute_m2::M2Candidate::ALL
                .into_iter()
                .map(|candidate| m2_models_dir.join(format!("{}.json", candidate.name())))
                .collect();
            let artifacts = ten_minute_m4::build_m4_recovery_artifacts(
                &ten_minute_m4::M4RecoverySources {
                    markouts,
                    microstructure_archives: microstructure,
                    future_oos_events,
                    frozen_models,
                },
                &output_dir,
                &ten_minute_m4::M4RecoveryArtifactConfig::default(),
            )?;
            print_m4_recovery_status(&artifacts, None, &output_dir);
        }
        TenMinuteM4Command::RecoveryStatus { output_dir } => {
            let artifacts = ten_minute_m4::load_m4_recovery_artifacts(&output_dir)?;
            let training = if output_dir
                .join(ten_minute_m4::M4_RECOVERY_TRAINING_COMPARISON_FILE)
                .is_file()
            {
                Some(ten_minute_m4::load_m4_recovery_training_comparison(
                    &output_dir,
                )?)
            } else {
                None
            };
            print_m4_recovery_status(&artifacts, training.as_ref(), &output_dir);
        }
        TenMinuteM4Command::TrainRecovered {
            recovery_dir,
            holdout_events,
        } => {
            let artifacts = ten_minute_m4::load_m4_recovery_artifacts(&recovery_dir)?;
            let config = ten_minute_m4::M4RecoveryTrainingConfig {
                training: ten_minute_m4::M4TrainingConfig {
                    holdout_events,
                    ..ten_minute_m4::M4TrainingConfig::default()
                },
                reconstruction_weight_grid: vec![0.25, 0.50, 0.75],
            };
            let comparison =
                ten_minute_m4::train_m4_recovery_comparison(&artifacts.ledger, &config)?;
            let datasets = ten_minute_m4::materialize_m4_recovery_datasets(
                &artifacts.ledger,
                comparison.selected_reconstruction_weight,
            )?;
            ten_minute_m4::persist_m4_recovery_datasets(&recovery_dir, &datasets)?;
            ten_minute_m4::persist_m4_recovery_training_comparison(&recovery_dir, &comparison)?;
            print_m4_recovery_status(&artifacts, Some(&comparison), &recovery_dir);
        }
        TenMinuteM4Command::TrainDualHead {
            recovery_dir,
            holdout_events,
        } => {
            let artifacts = ten_minute_m4::load_m4_recovery_artifacts(&recovery_dir)?;
            let comparison = ten_minute_m4::train_m4_dual_head_recovery_comparison(
                &artifacts.ledger,
                &ten_minute_m4::M4DualHeadTrainingConfig {
                    training: ten_minute_m4::M4TrainingConfig {
                        holdout_events,
                        ..ten_minute_m4::M4TrainingConfig::default()
                    },
                    m2_recovery_weight_grid: vec![0.0, 0.10, 0.25],
                    m3_recovery_weight_grid: vec![0.10, 0.25, 0.50],
                },
            )?;
            ten_minute_m4::persist_m4_dual_head_training_outputs(
                &recovery_dir,
                &artifacts.ledger,
                &comparison,
            )?;
            print_m4_dual_head_status(&comparison, &recovery_dir);
        }
        TenMinuteM4Command::DualHeadStatus { output_dir } => {
            let comparison = ten_minute_m4::load_m4_dual_head_training_comparison(&output_dir)?;
            print_m4_dual_head_status(&comparison, &output_dir);
        }
        TenMinuteM4Command::Train {
            markouts,
            microstructure,
            m2_models_dir,
            v3_candidate,
            output_dir,
            holdout_events,
        } => {
            let dataset = ten_minute_m4::build_m4_dataset_from_sources(
                &markouts,
                &microstructure,
                &output_dir,
                &ten_minute_m4::M4DatasetConfig::default(),
            )?;
            let training_config = ten_minute_m4::M4TrainingConfig {
                holdout_events,
                ..ten_minute_m4::M4TrainingConfig::default()
            };
            let preflight_blockers =
                ten_minute_m4::m4_preflight_blockers(&dataset, &training_config)?;
            if !preflight_blockers.is_empty() {
                let rejection = ten_minute_m4::persist_m4_preflight_rejection(
                    &output_dir,
                    &dataset,
                    &training_config,
                    preflight_blockers,
                )?;
                print_m4_preflight_rejection(&rejection, &output_dir);
                return Ok(());
            }
            let training = ten_minute_m4::train_m4_development(&dataset, &training_config)?;
            let baselines = ten_minute_m4::load_m4_frozen_baselines(&m2_models_dir, &v3_candidate)?;
            let evaluation = ten_minute_m4::evaluate_m4_holdout(
                &dataset,
                &training,
                &baselines,
                &ten_minute_m4::M4ReleaseRequirements::default(),
            )?;
            ten_minute_m4::persist_m4_evaluation(&output_dir, &evaluation)?;
            print_m4_report(&evaluation.report, &output_dir);
        }
        TenMinuteM4Command::Status { output_dir } => {
            let report_path = output_dir.join(ten_minute_m4::M4_TRAINING_REPORT_FILE);
            let report = match ten_minute_m4::load_m4_training_report(&report_path) {
                Ok(report) => report,
                Err(_) => {
                    let rejection = ten_minute_m4::load_m4_preflight_rejection(&report_path)?;
                    print_m4_preflight_rejection(&rejection, &output_dir);
                    return Ok(());
                }
            };
            let candidate_exists = output_dir.join(ten_minute_m4::M4_CANDIDATE_FILE).is_file();
            anyhow::ensure!(
                candidate_exists == report.candidate_created,
                "M4 report and candidate file state do not match"
            );
            print_m4_report(&report, &output_dir);
        }
        TenMinuteM4Command::PhaseStructure {
            dataset,
            output_dir,
        } => {
            let bytes = fs::read(&dataset)
                .with_context(|| format!("failed to read M4 dataset {}", dataset.display()))?;
            let dataset: ten_minute_m4::M4Dataset = serde_json::from_slice(&bytes)
                .with_context(|| format!("invalid M4 dataset {}", dataset.display()))?;
            ten_minute_m4::validate_m4_dataset(&dataset)?;
            let comparison = ten_minute_m4::compare_m4_phase_structures(
                &dataset,
                &ten_minute_m4::M4TrainingConfig::default(),
            )?;
            let report =
                ten_minute_m4::persist_m4_phase_structure_report(&output_dir, &comparison)?;
            print_m4_phase_structure_report(&report, &output_dir);
        }
        TenMinuteM4Command::PhaseStructureStatus { output_dir } => {
            let report = ten_minute_m4::load_m4_phase_structure_report(
                &output_dir.join(ten_minute_m4::M4_PHASE_STRUCTURE_REPORT_FILE),
            )?;
            print_m4_phase_structure_report(&report, &output_dir);
        }
    }
    Ok(())
}

fn print_m4_future_oos_status(
    identity: &ten_minute_m4::M4FutureOosIdentity,
    state: &ten_minute_m4::M4FutureOosState,
    report: &ten_minute_m4::M4FutureOosReport,
    added_predictions: usize,
    newly_settled: usize,
    output_dir: &Path,
) {
    println!("M4 固定十分钟 Future OOS · RESEARCH ONLY · NO TRADE · actionable=false");
    println!(
        "协议={} · OOS起点={} · 模型={} · 源身份={}",
        identity.target_protocol,
        identity.oos_start_ms,
        identity.model_artifact_sha256,
        identity.source_identity_sha256,
    );
    println!(
        "预测行={} · 已结算={} · 待结算={} · 完整双阶段事件={} · 本次新增={} · 本次结算={}",
        state.prediction_rows,
        state.settled_rows,
        state.pending_rows,
        report.paired_settled_events,
        added_predictions,
        newly_settled,
    );
    if let Some(diagnostics) = &report.diagnostics {
        print_m4_future_oos_metrics("整体", &diagnostics.overall);
        if let Some(metrics) = &diagnostics.m2 {
            print_m4_future_oos_metrics("M2头", metrics);
        }
        if let Some(metrics) = &diagnostics.m3 {
            print_m4_future_oos_metrics("M3头", metrics);
        }
    } else {
        println!("概率指标=等待启动后的真实结算样本");
    }
    println!(
        "阻断={} · 输出={}",
        if report.blockers.is_empty() {
            "无".to_string()
        } else {
            report.blockers.join(",")
        },
        output_dir.display(),
    );
}

fn print_m4_future_oos_metrics(label: &str, metrics: &ten_minute_m4::M4ProbabilityMetrics) {
    println!(
        "{label} · n={} · Brier={:.6} · LogLoss={:.6} · AUC={:.6} · ECE={:.6} · 高置信权重={:.1} · 高置信错判={}",
        metrics.row_count,
        metrics.brier,
        metrics.log_loss,
        metrics.auc,
        metrics.ece,
        metrics.high_confidence_event_weight,
        metrics.high_confidence_error_rate.map_or_else(
            || "N/A".to_string(),
            |value| format!("{:.1}%", value * 100.0)
        ),
    );
}

fn print_m4_dual_head_status(
    report: &ten_minute_m4::M4DualHeadTrainingComparison,
    output_dir: &Path,
) {
    println!("M4 双阶段概率头 · RESEARCH ONLY · NO TRADE · actionable=false");
    println!("M2头=Z+60秒动量 · M3头=距离结算线 · 参数与归一化完全隔离");
    println!(
        "恢复权重 M2={:.2} / M3={:.2} · 精确留出事件={} · 恢复训练 M2行={} / M3行={} · 边界后排除事件={}",
        report.selected_m2_recovery_weight,
        report.selected_m3_recovery_weight,
        report.holdout_event_ids.len(),
        report.recovered_m2_training_rows,
        report.recovered_m3_training_rows,
        report.excluded_post_boundary_recovered_events.len()
    );
    print_m4_dual_head_metrics("仅精确", &report.exact_holdout);
    print_m4_dual_head_metrics("精确+恢复", &report.blended_holdout);
    println!(
        "发布阻断={}",
        if report.blockers.is_empty() {
            "研究比较通过；仍未创建可执行候选".to_string()
        } else {
            report.blockers.join(",")
        }
    );
    println!("产物目录={}", output_dir.display());
}

fn print_m4_dual_head_metrics(label: &str, diagnostics: &ten_minute_m4::M4ProbabilityDiagnostics) {
    println!(
        "{label} 总体 · Brier={:.6} · LogLoss={:.6} · ECE={:.6} · AUC={:.6}",
        diagnostics.overall.brier,
        diagnostics.overall.log_loss,
        diagnostics.overall.ece,
        diagnostics.overall.auc
    );
    if let Some(m2) = &diagnostics.m2 {
        println!(
            "{label} M2 · Brier={:.6} · LogLoss={:.6} · ECE={:.6} · AUC={:.6}",
            m2.brier, m2.log_loss, m2.ece, m2.auc
        );
    }
    if let Some(m3) = &diagnostics.m3 {
        println!(
            "{label} M3 · Brier={:.6} · LogLoss={:.6} · ECE={:.6} · AUC={:.6}",
            m3.brier, m3.log_loss, m3.ece, m3.auc
        );
    }
}

fn print_m4_recovery_status(
    artifacts: &ten_minute_m4::M4RecoveryArtifacts,
    training: Option<&ten_minute_m4::M4RecoveryTrainingComparison>,
    output_dir: &Path,
) {
    let audit = &artifacts.ledger.audit;
    println!("M4 分层恢复 · 研究专用 · 不可执行 · actionable=false");
    println!(
        "事件={} · 事件阶段={} = 精确{} + 重建{} + 部分{} + 拒绝{} · 可训练阶段={}",
        audit.known_events,
        audit.known_event_phases,
        audit.exact_event_phases,
        audit.reconstructed_event_phases,
        audit.partial_event_phases,
        audit.rejected_event_phases,
        audit.trainable_event_phases,
    );
    println!(
        "重复输入={} · 拒绝事件={} · 缺失可选源={}",
        audit.duplicate_input_rows,
        audit.rejected_events,
        artifacts.manifest.missing_optional_sources.len()
    );
    for (candidate, summary) in &artifacts.manifest.legacy_training_summaries {
        println!(
            "旧训练摘要 {candidate} · 事件={} · 行={} · 无事件ID · 未纳入恢复训练",
            summary.independent_events, summary.rows
        );
    }
    println!("审计目录={}", output_dir.display());
    match training {
        Some(report) => {
            println!(
                "恢复权重={:.2} · 严格精确留出={} · 排除边界后重建事件={}",
                report.selected_reconstruction_weight,
                report.holdout_event_ids.len(),
                report.excluded_post_boundary_reconstructed_events.len()
            );
            println!(
                "精确模型留出 Brier={:.6} · LogLoss={:.6} · ECE={:.6} · AUC={:.6}",
                report.exact_holdout.overall.brier,
                report.exact_holdout.overall.log_loss,
                report.exact_holdout.overall.ece,
                report.exact_holdout.overall.auc
            );
            println!(
                "融合模型留出 Brier={:.6} · LogLoss={:.6} · ECE={:.6} · AUC={:.6}",
                report.blended_holdout.overall.brier,
                report.blended_holdout.overall.log_loss,
                report.blended_holdout.overall.ece,
                report.blended_holdout.overall.auc
            );
            println!(
                "发布阻断={}",
                if report.blockers.is_empty() {
                    "仍为研究模型（未创建候选）".to_string()
                } else {
                    report.blockers.join(",")
                }
            );
        }
        None => println!("训练状态=尚未启动（先完成恢复对账）"),
    }
}

fn print_m4_phase_structure_report(
    report: &ten_minute_m4::M4PhaseStructureDevelopmentReport,
    output_dir: &Path,
) {
    println!("M4 阶段结构开发 OOF · RESEARCH ONLY · NO TRADE · actionable=false");
    println!(
        "开发事件={} · 封存留出={} · OOF事件={} · 行={} · 折={}",
        report.development_events,
        report.holdout_events,
        report.oof_independent_events,
        report.oof_rows,
        report.fold_count
    );
    println!(
        "incumbent_full · L2={:.3} · Brier={:.6} · LogLoss={:.6} · ECE={:.6} · AUC={:.6}",
        report.incumbent_selected_l2,
        report.incumbent_diagnostics.overall.brier,
        report.incumbent_diagnostics.overall.log_loss,
        report.incumbent_diagnostics.overall.ece,
        report.incumbent_diagnostics.overall.auc
    );
    for result in &report.results {
        println!(
            "{} · L2={:.3} · Brier={:.6} · LogLoss={:.6} · ECE={:.6} · AUC={:.6}",
            result.structure.name(),
            result.selected_l2,
            result.diagnostics.overall.brier,
            result.diagnostics.overall.log_loss,
            result.diagnostics.overall.ece,
            result.diagnostics.overall.auc
        );
    }
    println!(
        "开发胜者={} · 非最终OOS结论",
        report.development_winner.name()
    );
    println!(
        "报告 {}",
        output_dir
            .join(ten_minute_m4::M4_PHASE_STRUCTURE_REPORT_FILE)
            .display()
    );
}

fn print_m4_preflight_rejection(report: &ten_minute_m4::M4PreflightRejection, output_dir: &Path) {
    println!("M4 统一概率模型 · 研究专用 · 不可执行 · actionable=false");
    println!(
        "预检拒绝 · 有效事件={} · 所需事件={} · 行={}",
        report.independent_events, report.required_events, report.rows
    );
    println!("阻断={}", report.blockers.join(","));
    println!("候选=未生成");
    println!(
        "报告 {}",
        output_dir
            .join(ten_minute_m4::M4_TRAINING_REPORT_FILE)
            .display()
    );
}

fn print_m4_report(report: &ten_minute_m4::M4TrainingReport, output_dir: &Path) {
    println!("M4 统一概率模型 · 研究专用 · 不可执行 · actionable=false");
    println!(
        "开发事件={} · 封存留出={} · 行={} · L2={:.3}",
        report.development_events, report.holdout_events, report.holdout_rows, report.selected_l2
    );
    println!(
        "M4      Brier={:.6} · LogLoss={:.6} · ECE={:.6} · AUC={:.6}",
        report.m4.overall.brier,
        report.m4.overall.log_loss,
        report.m4.overall.ece,
        report.m4.overall.auc
    );
    println!(
        "主基线  Brier={:.6} · LogLoss={:.6} · ECE={:.6} · AUC={:.6}",
        report.primary.overall.brier,
        report.primary.overall.log_loss,
        report.primary.overall.ece,
        report.primary.overall.auc
    );
    if let (Some(m4_m2), Some(primary_m2), Some(m4_m3), Some(primary_m3)) = (
        report.m4.m2.as_ref(),
        report.primary.m2.as_ref(),
        report.m4.m3.as_ref(),
        report.primary.m3.as_ref(),
    ) {
        println!(
            "阶段差异  M2 Brier={:+.6} · M3 Brier={:+.6}",
            m4_m2.brier - primary_m2.brier,
            m4_m3.brier - primary_m3.brier
        );
    }
    println!(
        "门禁={} · 候选={}",
        if report.blockers.is_empty() {
            "通过".to_string()
        } else {
            report.blockers.join(",")
        },
        if report.candidate_created {
            "已生成"
        } else {
            "未生成"
        }
    );
    println!(
        "报告 {}",
        output_dir
            .join(ten_minute_m4::M4_TRAINING_REPORT_FILE)
            .display()
    );
    println!(
        "可靠性 {}",
        output_dir
            .join(ten_minute_m4::M4_RELIABILITY_FILE)
            .display()
    );
    println!(
        "候选 {}",
        output_dir.join(ten_minute_m4::M4_CANDIDATE_FILE).display()
    );
}

fn dispatch_ten_minute_path_risk(command: TenMinutePathRiskCommand) -> anyhow::Result<()> {
    match command {
        TenMinutePathRiskCommand::Train {
            markouts,
            microstructure,
            output_dir,
            min_windows_per_phase,
            optimization_iterations,
            max_path_gap_ms,
            max_snapshot_age_ms,
        } => {
            anyhow::ensure!(markouts.is_file(), "PathRisk markout source is missing");
            anyhow::ensure!(
                microstructure.is_file(),
                "PathRisk microstructure source is missing"
            );
            anyhow::ensure!(
                output_dir != markouts && output_dir != microstructure,
                "PathRisk output directory must differ from every input path"
            );
            let dataset = ten_minute_path_risk::build_path_risk_dataset(
                &markouts,
                &microstructure,
                &ten_minute_path_risk::PathRiskDatasetConfig {
                    max_path_gap_ms,
                    max_snapshot_age_ms,
                    ..ten_minute_path_risk::PathRiskDatasetConfig::default()
                },
            )?;
            let output = ten_minute_path_risk::train_path_risk_model(
                &dataset,
                &ten_minute_path_risk::PathRiskTrainingConfig {
                    min_windows_per_phase,
                    optimization_iterations,
                    ..ten_minute_path_risk::PathRiskTrainingConfig::default()
                },
            )?;
            let artifact_path = output_dir.join("path_risk_v1.json");
            ten_minute_path_risk::persist_path_risk_artifact_atomic(&artifact_path, &output)?;
            write_path_risk_json_atomic(
                &output_dir.join("dataset_manifest_v1.json"),
                &dataset.manifest,
            )?;
            write_path_risk_json_atomic(
                &output_dir.join("training_report_v1.json"),
                &output.report,
            )?;
            print_path_risk_training_status(&output);
            println!("模型 {}", artifact_path.display());
        }
        TenMinutePathRiskCommand::L2Sweep {
            markouts,
            microstructure,
            output_dir,
            l2,
            min_windows_per_phase,
            optimization_iterations,
            max_path_gap_ms,
            max_snapshot_age_ms,
        } => {
            anyhow::ensure!(markouts.is_file(), "PathRisk markout source is missing");
            anyhow::ensure!(
                microstructure.is_file(),
                "PathRisk microstructure source is missing"
            );
            anyhow::ensure!(
                output_dir != markouts && output_dir != microstructure,
                "PathRisk L2 output directory must differ from every input path"
            );
            let dataset = ten_minute_path_risk::build_path_risk_dataset(
                &markouts,
                &microstructure,
                &ten_minute_path_risk::PathRiskDatasetConfig {
                    max_path_gap_ms,
                    max_snapshot_age_ms,
                    ..ten_minute_path_risk::PathRiskDatasetConfig::default()
                },
            )?;
            let output = ten_minute_path_risk::train_path_risk_l2_sweep(
                &dataset,
                &l2,
                &ten_minute_path_risk::PathRiskTrainingConfig {
                    min_windows_per_phase,
                    optimization_iterations,
                    ..ten_minute_path_risk::PathRiskTrainingConfig::default()
                },
            )?;
            ten_minute_path_risk::persist_path_risk_l2_sweep_atomic(
                &output_dir,
                &dataset.manifest,
                &output,
            )?;
            print_path_risk_l2_sweep(&output);
            println!("扫描目录 {}", output_dir.display());
        }
        TenMinutePathRiskCommand::StructuralSweep {
            markouts,
            microstructure,
            output_dir,
            min_training_windows,
            requested_folds,
            optimization_iterations,
            l2,
            min_aggregate_improvement,
            max_coverage_error,
            max_path_gap_ms,
            max_snapshot_age_ms,
        } => {
            anyhow::ensure!(markouts.is_file(), "PathRisk markout source is missing");
            anyhow::ensure!(
                microstructure.is_file(),
                "PathRisk microstructure source is missing"
            );
            anyhow::ensure!(
                output_dir != markouts && output_dir != microstructure,
                "PathRisk structural output directory must differ from every input path"
            );
            let dataset = ten_minute_path_risk::build_path_risk_dataset(
                &markouts,
                &microstructure,
                &ten_minute_path_risk::PathRiskDatasetConfig {
                    max_path_gap_ms,
                    max_snapshot_age_ms,
                    ..ten_minute_path_risk::PathRiskDatasetConfig::default()
                },
            )?;
            let output = ten_minute_path_risk::train_path_risk_structural_sweep(
                &dataset,
                &ten_minute_path_risk::PathRiskStructuralTrainingConfig {
                    min_training_windows,
                    requested_folds,
                    optimization_iterations,
                    l2,
                    min_aggregate_improvement,
                    max_coverage_error,
                    ..ten_minute_path_risk::PathRiskStructuralTrainingConfig::default()
                },
            )?;
            ten_minute_path_risk::persist_path_risk_structural_sweep_atomic(
                &output_dir,
                &dataset.manifest,
                &output,
            )?;
            print_path_risk_structural_sweep(&output);
            println!("训练目录 {}", output_dir.display());
        }
        TenMinutePathRiskCommand::CalibrateShape {
            markouts,
            microstructure,
            output_dir,
            min_training_windows,
            requested_folds,
            outer_embargo_windows,
            calibration_fraction,
            min_calibration_windows,
            calibration_embargo_windows,
            optimization_iterations,
            l2,
            min_aggregate_improvement,
            max_coverage_error,
            max_raw_regression,
            max_path_gap_ms,
            max_snapshot_age_ms,
        } => {
            anyhow::ensure!(markouts.is_file(), "PathRisk markout source is missing");
            anyhow::ensure!(
                microstructure.is_file(),
                "PathRisk microstructure source is missing"
            );
            anyhow::ensure!(
                output_dir != markouts && output_dir != microstructure,
                "Path-Shape calibration output directory must differ from every input path"
            );
            let dataset = ten_minute_path_risk::build_path_risk_dataset(
                &markouts,
                &microstructure,
                &ten_minute_path_risk::PathRiskDatasetConfig {
                    max_path_gap_ms,
                    max_snapshot_age_ms,
                    ..ten_minute_path_risk::PathRiskDatasetConfig::default()
                },
            )?;
            let output = ten_minute_path_risk::train_path_shape_calibration(
                &dataset,
                &ten_minute_path_risk::PathShapeCalibrationConfig {
                    min_training_windows,
                    requested_folds,
                    outer_embargo_windows,
                    calibration_fraction,
                    min_calibration_windows,
                    calibration_embargo_windows,
                    optimization_iterations,
                    l2,
                    min_aggregate_improvement,
                    max_coverage_error,
                    max_raw_regression,
                    ..ten_minute_path_risk::PathShapeCalibrationConfig::default()
                },
            )?;
            ten_minute_path_risk::persist_path_shape_calibration_atomic(
                &output_dir,
                &dataset.manifest,
                &output,
            )?;
            print_path_shape_calibration(&output);
            println!("训练目录 {}", output_dir.display());
        }
        TenMinutePathRiskCommand::Status { artifact } => {
            let output = ten_minute_path_risk::load_path_risk_artifact(&artifact)?;
            print_path_risk_training_status(&output);
            println!("模型 {}", artifact.display());
        }
        TenMinutePathRiskCommand::Oos { command } => match command {
            TenMinutePathRiskOosCommand::Init {
                artifact,
                samples,
                markouts,
                microstructure,
                output_dir,
            } => {
                let result = ten_minute_path_risk::initialize_path_risk_future_oos(
                    &output_dir,
                    &artifact,
                    &samples,
                    &markouts,
                    &microstructure,
                    &ten_minute_path_risk::PathRiskFutureConfig::default(),
                )?;
                print_path_risk_oos_status("已初始化", &result);
                println!("运行目录 {}", output_dir.display());
            }
            TenMinutePathRiskOosCommand::InitStructural {
                candidate,
                samples,
                markouts,
                microstructure,
                output_dir,
            } => {
                let result = ten_minute_path_risk::initialize_path_risk_structural_future_oos(
                    &output_dir,
                    &candidate,
                    &samples,
                    &markouts,
                    &microstructure,
                    &ten_minute_path_risk::PathRiskFutureConfig::default(),
                )?;
                print_path_risk_oos_status("Path-Shape 已初始化", &result);
                println!("运行目录 {}", output_dir.display());
            }
            TenMinutePathRiskOosCommand::Update { output_dir } => {
                let result = ten_minute_path_risk::update_path_risk_future_oos(&output_dir)?;
                print_path_risk_oos_status("已更新", &result);
            }
            TenMinutePathRiskOosCommand::Status { output_dir } => {
                let state = ten_minute_path_risk::load_path_risk_runtime_state(&output_dir)?;
                let report = ten_minute_path_risk::load_path_risk_oos_report(&output_dir)?;
                anyhow::ensure!(
                    state.identity_sha256 == report.identity_sha256,
                    "PathRisk runtime state/report identity mismatch"
                );
                print_path_risk_oos_status(
                    "状态",
                    &ten_minute_path_risk::PathRiskFutureUpdateResult {
                        state,
                        report,
                        added_predictions: 0,
                        added_settlements: 0,
                    },
                );
            }
        },
    }
    Ok(())
}

fn print_path_risk_l2_sweep(output: &ten_minute_path_risk::PathRiskL2SweepOutput) {
    println!("[PathRisk L2扫描] 历史预训练 · RESEARCH ONLY · NO TRADE · actionable=false");
    println!(
        "sweep={} · 截止={} · 候选={}",
        output.sweep_id,
        output.dataset_cutoff_ms,
        output.candidates.len()
    );
    for candidate in &output.candidates {
        for report in &candidate.output.report.phase_reports {
            let phase = match report.phase {
                ten_minute_path_risk::PathRiskPhase::Seconds120 => "120秒",
                ten_minute_path_risk::PathRiskPhase::Seconds180 => "180秒",
            };
            let improvement = (report.baseline_pinball_loss - report.holdout_pinball_loss)
                / report.baseline_pinball_loss
                * 100.0;
            println!(
                "L2={:.3} · {phase} · Pinball={:.6} · 基线={:.6} · 改善={:+.3}% · 覆盖={:.1}%/{:.1}%/{:.1}% · 首次路径LogLoss={:.6}/{:.6} · 阻断={}",
                candidate.l2,
                report.holdout_pinball_loss,
                report.baseline_pinball_loss,
                improvement,
                report.p50_coverage * 100.0,
                report.p80_coverage * 100.0,
                report.p95_coverage * 100.0,
                report.first_side_log_loss,
                report.baseline_first_side_log_loss,
                if report.blockers.is_empty() {
                    "none".to_string()
                } else {
                    report.blockers.join(",")
                },
            );
        }
    }
    for comparison in &output.pairwise_differences {
        let left = output
            .candidates
            .iter()
            .find(|candidate| candidate.candidate_id == comparison.left_candidate_id)
            .map(|candidate| candidate.l2)
            .unwrap_or_default();
        let right = output
            .candidates
            .iter()
            .find(|candidate| candidate.candidate_id == comparison.right_candidate_id)
            .map(|candidate| candidate.l2)
            .unwrap_or_default();
        let phase = match comparison.phase {
            ten_minute_path_risk::PathRiskPhase::Seconds120 => "120秒",
            ten_minute_path_risk::PathRiskPhase::Seconds180 => "180秒",
        };
        println!(
            "候选差异 L2={left:.3}↔{right:.3} · {phase} · 平均绝对分位差={:.6}bps · n={}",
            comparison.mean_absolute_excursion_quantile_difference_bps, comparison.holdout_rows,
        );
    }
}

fn print_path_risk_structural_sweep(output: &ten_minute_path_risk::PathRiskStructuralSweepOutput) {
    println!(
        "[PathRisk 结构训练] 固定十分钟剩余路径 · 纯路径 · RESEARCH ONLY · NO TRADE · actionable=false"
    );
    println!(
        "sweep={} · 截止={} · L2={:.3} · 折叠={} · 候选={}",
        output.sweep_id,
        output.dataset_cutoff_ms,
        output.l2,
        output.requested_folds,
        output.candidates.len()
    );
    for candidate in &output.candidates {
        let label = match candidate.kind {
            ten_minute_path_risk::PathRiskVariantKind::Stable => "Path-Stable",
            ten_minute_path_risk::PathRiskVariantKind::Shape => "Path-Shape",
            ten_minute_path_risk::PathRiskVariantKind::Pooled => "Path-Pooled",
        };
        let improving_folds = candidate
            .fold_reports
            .iter()
            .filter(|fold| fold.improves_over_baseline)
            .count();
        println!(
            "[{label}] 状态={:?} · 改善折叠={improving_folds}/{} · 阻断={}",
            candidate.model.state,
            candidate.fold_reports.len(),
            if candidate.blockers.is_empty() {
                "none".to_string()
            } else {
                candidate.blockers.join(",")
            }
        );
        for phase in ten_minute_path_risk::PathRiskPhase::ALL {
            let reports = candidate
                .fold_reports
                .iter()
                .flat_map(|fold| &fold.phase_reports)
                .filter(|report| report.phase == phase)
                .collect::<Vec<_>>();
            let count = reports.len() as f64;
            let mean = |value: fn(&ten_minute_path_risk::PathRiskStructuralPhaseReport) -> f64| {
                reports.iter().map(|report| value(report)).sum::<f64>() / count
            };
            let loss = mean(|report| report.holdout_pinball_loss);
            let baseline = mean(|report| report.baseline_pinball_loss);
            let improvement = if baseline > 0.0 {
                (baseline - loss) / baseline * 100.0
            } else {
                0.0
            };
            let phase_label = match phase {
                ten_minute_path_risk::PathRiskPhase::Seconds120 => "120秒",
                ten_minute_path_risk::PathRiskPhase::Seconds180 => "180秒",
            };
            println!(
                "  {phase_label} · Pinball={loss:.6} · 基线={baseline:.6} · 改善={improvement:+.3}% · 覆盖={:.1}%/{:.1}%/{:.1}% · 覆盖误差={:.2}%",
                mean(|report| report.p50_coverage) * 100.0,
                mean(|report| report.p80_coverage) * 100.0,
                mean(|report| report.p95_coverage) * 100.0,
                mean(|report| report.coverage_error) * 100.0,
            );
        }
    }
}

fn print_path_shape_calibration(output: &ten_minute_path_risk::PathShapeCalibrationOutput) {
    println!("[Path-Shape 校准] 固定十分钟剩余路径 · RESEARCH ONLY · NO TRADE · actionable=false");
    let folds = output.fold_reports.len() as f64;
    let raw = output
        .fold_reports
        .iter()
        .map(|fold| fold.raw_aggregate_pinball_loss)
        .sum::<f64>()
        / folds;
    let calibrated = output
        .fold_reports
        .iter()
        .map(|fold| fold.calibrated_aggregate_pinball_loss)
        .sum::<f64>()
        / folds;
    let baseline = output
        .fold_reports
        .iter()
        .map(|fold| fold.aggregate_baseline_pinball_loss)
        .sum::<f64>()
        / folds;
    let versus_baseline = relative_loss_improvement(calibrated, baseline);
    let versus_raw = relative_loss_improvement(calibrated, raw);
    println!(
        "整体 · 原始={raw:.6} · 校准={calibrated:.6} · 基线={baseline:.6} · 对基线={versus_baseline:+.3}% · 对原始={versus_raw:+.3}%"
    );
    for phase in ten_minute_path_risk::PathRiskPhase::ALL {
        let reports = output
            .fold_reports
            .iter()
            .flat_map(|fold| &fold.phase_reports)
            .filter(|report| report.phase == phase)
            .collect::<Vec<_>>();
        let count = reports.len() as f64;
        let mean = |value: fn(&ten_minute_path_risk::PathShapeCalibrationPhaseReport) -> f64| {
            reports.iter().map(|report| value(report)).sum::<f64>() / count
        };
        let maximum_coverage_error = reports
            .iter()
            .map(|report| report.calibrated_coverage_error)
            .fold(0.0_f64, f64::max);
        let phase_label = match phase {
            ten_minute_path_risk::PathRiskPhase::Seconds120 => "120秒",
            ten_minute_path_risk::PathRiskPhase::Seconds180 => "180秒",
        };
        println!(
            "{phase_label} · 原始={:.6} · 校准={:.6} · 基线={:.6} · 覆盖={:.1}%/{:.1}%/{:.1}% · 最大覆盖误差={:.2}%",
            mean(|report| report.raw_pinball_loss),
            mean(|report| report.calibrated_pinball_loss),
            mean(|report| report.baseline_pinball_loss),
            mean(|report| report.calibrated_p50_coverage) * 100.0,
            mean(|report| report.calibrated_p80_coverage) * 100.0,
            mean(|report| report.calibrated_p95_coverage) * 100.0,
            maximum_coverage_error * 100.0,
        );
    }
    let improving_folds = output
        .fold_reports
        .iter()
        .filter(|fold| fold.improves_over_baseline)
        .count();
    println!(
        "状态={:?} · 改善折叠={improving_folds}/{} · 阻断={}",
        output.state,
        output.fold_reports.len(),
        if output.blockers.is_empty() {
            "none".to_string()
        } else {
            output.blockers.join(",")
        }
    );
}

fn relative_loss_improvement(loss: f64, baseline: f64) -> f64 {
    if baseline > 0.0 {
        (baseline - loss) / baseline * 100.0
    } else {
        0.0
    }
}

fn print_path_risk_oos_status(
    label: &str,
    result: &ten_minute_path_risk::PathRiskFutureUpdateResult,
) {
    println!("[PathRisk OOS] {label} · 路径分布 · RESEARCH ONLY · NO TRADE · actionable=false");
    println!(
        "窗口={} · 本次预测={} · 本次结算={} · 更新时间={}",
        result.report.independent_windows,
        result.added_predictions,
        result.added_settlements,
        result.state.updated_at_ms
    );
    for phase_report in &result.report.phase_reports {
        let phase = match phase_report.phase {
            ten_minute_path_risk::PathRiskPhase::Seconds120 => "120秒",
            ten_minute_path_risk::PathRiskPhase::Seconds180 => "180秒",
        };
        println!(
            "{phase} · 路径预测={} · 路径结算={} · P50/P80/P95覆盖(上)={}/{}/{} · (下)={}/{}/{}",
            phase_report.predictions,
            phase_report.settlements,
            format_optional_percent(phase_report.upper_p50_coverage),
            format_optional_percent(phase_report.upper_p80_coverage),
            format_optional_percent(phase_report.upper_p95_coverage),
            format_optional_percent(phase_report.lower_p50_coverage),
            format_optional_percent(phase_report.lower_p80_coverage),
            format_optional_percent(phase_report.lower_p95_coverage),
        );
    }
    if let Some(event) = result.state.events.last() {
        println!(
            "当前窗口 {} · {}→{}",
            event.window_id, event.window_start_ms, event.target_settlement_ms
        );
        for phase in ten_minute_path_risk::PathRiskPhase::ALL {
            let phase_state = &event.phases[&phase];
            let label = match phase {
                ten_minute_path_risk::PathRiskPhase::Seconds120 => "120秒",
                ten_minute_path_risk::PathRiskPhase::Seconds180 => "180秒",
            };
            if let Some(prediction) = &phase_state.prediction {
                let path = &prediction.distribution;
                println!(
                    "[路径预测 {label}] 上行极值 P50/P80/P95={:.2}/{:.2}/{:.2}bps · 下行极值={:.2}/{:.2}/{:.2}bps · 首次显著路径 上/下/未触及={:.1}%/{:.1}%/{:.1}% · 状态={:?}",
                    path.upper_excursion.p50,
                    path.upper_excursion.p80,
                    path.upper_excursion.p95,
                    path.lower_excursion.p50,
                    path.lower_excursion.p80,
                    path.lower_excursion.p95,
                    path.first_upper_probability * 100.0,
                    path.first_lower_probability * 100.0,
                    path.neither_probability * 100.0,
                    phase_state.lifecycle,
                );
            } else {
                println!(
                    "[路径预测 {label}] WAIT · 计划={} · 状态={:?} · 原因={}",
                    phase_state.scheduled_observation_ms,
                    phase_state.lifecycle,
                    phase_state.reason.as_deref().unwrap_or("none")
                );
            }
            if let Some(settlement) = &phase_state.settlement {
                println!(
                    "[路径结算 {label}] 最大上行={:.2}bps@{}ms · 最大下行={:.2}bps@{}ms · 首次显著路径={}",
                    settlement.max_up_bps,
                    settlement.max_up_offset_ms,
                    settlement.max_down_bps,
                    settlement.max_down_offset_ms,
                    settlement.first_material_side,
                );
            }
        }
    }
}

fn format_optional_percent(value: Option<f64>) -> String {
    value.map_or_else(|| "--".into(), |value| format!("{:.1}%", value * 100.0))
}

fn print_path_risk_training_status(output: &ten_minute_path_risk::PathRiskTrainingOutput) {
    println!("[PathRisk] 路径分布模型 · RESEARCH ONLY · NO TRADE · actionable=false");
    println!(
        "artifact={} · 截止={} · 状态={:?}",
        output.artifact_id, output.model.training_cutoff_ms, output.model.state
    );
    for report in &output.report.phase_reports {
        let phase = match report.phase {
            ten_minute_path_risk::PathRiskPhase::Seconds120 => "120秒",
            ten_minute_path_risk::PathRiskPhase::Seconds180 => "180秒",
        };
        println!(
            "{phase} · 训练/选择/留出={}/{}/{} · 路径尺度={:.3}bps · Pinball={:.6} · 基线={:.6}",
            report.training_windows,
            report.selection_windows,
            report.holdout_windows,
            report.material_move_bps,
            report.holdout_pinball_loss,
            report.baseline_pinball_loss,
        );
        println!(
            "  覆盖 P50/P80/P95={:.1}%/{:.1}%/{:.1}% · 阻断={}",
            report.p50_coverage * 100.0,
            report.p80_coverage * 100.0,
            report.p95_coverage * 100.0,
            if report.blockers.is_empty() {
                "none".to_string()
            } else {
                report.blockers.join(",")
            }
        );
    }
}

fn write_path_risk_json_atomic<T: serde::Serialize>(path: &Path, value: &T) -> anyhow::Result<()> {
    anyhow::ensure!(
        !path.exists(),
        "PathRisk output already exists: {}",
        path.display()
    );
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let temporary = path.with_extension(format!("tmp-{}", std::process::id()));
    let result = (|| {
        fs::write(&temporary, serde_json::to_vec_pretty(value)?)?;
        fs::rename(&temporary, path)?;
        anyhow::Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temporary);
    }
    result
}

fn print_m2_live_status(label: &str, appended_rows: usize, state: &ten_minute_m2::M2LiveState) {
    println!("[M2/M3实时影子] {label} · RESEARCH ONLY · NO TRADE · actionable=false");
    println!(
        "事件={} · 更新时间={} · 本次终态行={}",
        state.events.len(),
        state.updated_at_ms,
        appended_rows
    );
    let Some(event) = state.events.last() else {
        println!("等待当前十分钟窗口");
        return;
    };
    println!(
        "窗口={} · 开始={} · 固定结算={}",
        event.event_cluster_id, event.window_start_ms, event.target_settlement_ms
    );
    for candidate in ten_minute_m2::M2Candidate::ALL {
        let candidate_state = &event.candidates[candidate.name()];
        if let Some(prediction) = &candidate_state.prediction {
            println!(
                "{} · P(UP)={:.6} · P(DOWN)={:.6} · 出数={} · 状态={:?}",
                candidate.name(),
                prediction.up_probability,
                prediction.down_probability,
                prediction.predicted_at_ms,
                candidate_state.lifecycle
            );
        } else {
            println!(
                "{} · WAIT · 计划={} · 状态={:?} · 原因={}",
                candidate.name(),
                candidate_state.scheduled_observation_ms,
                candidate_state.lifecycle,
                candidate_state.reason.as_deref().unwrap_or("none")
            );
        }
    }
}

fn print_m2_future_status(
    label: &str,
    frozen_cutoff_ms: i64,
    added_events: usize,
    report: &ten_minute_m2::M2FutureReport,
) {
    println!("[M2/M3未来OOS] {label} · 研究验证·不可执行");
    println!(
        "冻结截止={} · 正式未来OOS={} · 本次新增={}",
        frozen_cutoff_ms, report.independent_events, added_events
    );
    for candidate in ten_minute_m2::M2Candidate::ALL {
        let name = candidate.name();
        let Some(candidate_report) = report.candidates.get(name) else {
            println!("{name} · 报告缺失");
            continue;
        };
        if let Some(metrics) = &candidate_report.metrics {
            println!(
                "{name} · 样本={} · Brier={:.6} · LogLoss={:.6} · AUC={:.6} · ECE={:.6}",
                candidate_report.events, metrics.brier, metrics.log_loss, metrics.auc, metrics.ece,
            );
        } else {
            println!("{name} · 样本=0 · 等待未来样本");
        }
        println!("  阻断={}", candidate_report.blockers.join(","));
    }
}

fn print_m3_v3_future_status(
    label: &str,
    added_events: usize,
    state: &ten_minute_m2::M3V3FutureState,
    report: &ten_minute_m2::M3V3FutureReport,
) {
    println!("[M3-v3校准] {label} · 成对未来OOS · 研究专用 · 不可执行");
    println!(
        "冻结开发截止={} · 正式未来OOS={} · 本次新增={} · 初步检查={}",
        state.identity.frozen_cutoff_ms,
        report.events,
        added_events,
        if report.initial_checkpoint_reached {
            "已达到"
        } else {
            "未达到"
        }
    );
    if let (Some(raw), Some(calibrated)) = (&report.raw_metrics, &report.calibrated_metrics) {
        println!(
            "原始M3-v2 · Brier={:.6} · LogLoss={:.6} · AUC={:.6} · ECE={:.6}",
            raw.brier, raw.log_loss, raw.auc, raw.ece
        );
        println!(
            "校准M3-v3 · Brier={:.6} · LogLoss={:.6} · AUC={:.6} · ECE={:.6}",
            calibrated.brier, calibrated.log_loss, calibrated.auc, calibrated.ece
        );
        println!(
            "成对改善 · Brier={:.6} · LogLoss={:.6}",
            report.brier_improvement.unwrap_or_default(),
            report.log_loss_improvement.unwrap_or_default()
        );
    } else {
        println!("原始M3-v2 / 校准M3-v3 · 等待截止线之后的新结算样本");
    }
    println!(
        "阶段={:?} · 阻断={}",
        report.readiness,
        if report.blockers.is_empty() {
            "无".to_string()
        } else {
            report.blockers.join(",")
        }
    );
}

pub(super) async fn dispatch(command: Command) -> anyhow::Result<()> {
    match command {
        Command::CrowdEntryForecast {
            config,
            liquidity_url,
            output_dir,
        } => {
            let config = load_required_config(&config)?;
            crowd_entry::run(config, liquidity_url, output_dir).await?;
        }
        Command::TenMinuteM2 { command } => dispatch_ten_minute_m2(command)?,
        Command::TenMinuteM4 { command } => dispatch_ten_minute_m4(command)?,
        Command::TenMinutePathRisk { command } => dispatch_ten_minute_path_risk(command)?,
        Command::CrowdEntryJointPath { command } => match command {
            CrowdEntryJointPathCommand::Build {
                states,
                markouts,
                v5_samples,
                candidate_artifact,
                promoted_artifact,
                report,
                paths,
            } => build_crowd_entry_joint_path(
                &states,
                &markouts,
                &v5_samples,
                &candidate_artifact,
                &promoted_artifact,
                &report,
                paths,
            )?,
            CrowdEntryJointPathCommand::Validate { artifact } => {
                validate_crowd_entry_joint_path_artifact(&artifact)?
            }
        },
        Command::CrowdEntryDualShadow { command } => match command {
            CrowdEntryDualShadowCommand::Report { input_dir, output } => {
                let report = crowd_entry_dual_shadow::build_dual_shadow_health_report(
                    &input_dir,
                    chrono::Utc::now().timestamp_millis(),
                )?;
                crowd_entry_dual_shadow::persist_dual_shadow_health_report_atomic(
                    &output, &report,
                )?;
                println!("Crowd Entry dual-shadow health");
                println!(
                    "events: first-ready={} paired={} duplicates={} late={} flat={} missing={} mismatch={}",
                    report.counts.independent_scored_first_ready_events,
                    report.counts.exact_paired_comparisons,
                    report.counts.duplicate_rows,
                    report.counts.late_settlements,
                    report.counts.flat_settlements,
                    report.counts.missing_settlements,
                    report.counts.timestamp_mismatches,
                );
                println!(
                    "72h pilot: {} · 14d promotion: {}",
                    if report.pilot_72h.ready {
                        "ready"
                    } else {
                        "blocked"
                    },
                    if report.promotion_14d.ready {
                        "ready"
                    } else {
                        "blocked"
                    },
                );
                for blocker in &report.promotion_14d.blockers {
                    println!("blocker: {blocker}");
                }
                println!("report: {}", output.display());
                println!("Paper/Live: unchanged");
            }
        },
        Command::ArchiveGeneration { command } => match command {
            ArchiveGenerationCommand::Plan {
                root,
                config,
                archive_root,
                run_id,
            } => {
                let plan = archive::plan_generation(&ArchiveOptions {
                    root,
                    config_path: config,
                    archive_root,
                    run_id,
                })?;
                println!("ENGINE GENERATION ARCHIVE PLAN");
                println!("generation: {}", plan.generation_id);
                println!("archive:    {}", plan.archive_path.display());
                println!("files:      {}", plan.file_count);
                println!("bytes:      {}", plan.total_bytes);
                println!("inventory:");
                for file in plan.files {
                    println!("  {}  ({} bytes)", file.source, file.size);
                }
            }
            ArchiveGenerationCommand::Run {
                root,
                config,
                archive_root,
                run_id,
                start_after,
            } => {
                let options = ArchiveOptions {
                    root,
                    config_path: config,
                    archive_root,
                    run_id,
                };
                let result = archive::archive_generation(&options)?;
                println!("ENGINE GENERATION ARCHIVE VERIFIED");
                println!("generation: {}", result.generation_id);
                println!("archive:    {}", result.archive_path.display());
                println!("files:      {}", result.file_count);
                println!("bytes:      {}", result.total_bytes);
                println!("tarball:    {}", result.tarball_path.display());
                println!("sha256:     {}", result.tarball_sha256);
                if start_after {
                    start_fresh_research(&options.root, &options.config_path)?;
                }
            }
            ArchiveGenerationCommand::Verify { archive } => {
                let verified = archive::verify_archive(&archive)?;
                println!("ENGINE GENERATION ARCHIVE VERIFIED");
                println!("generation: {}", verified.generation_id);
                println!("archive:    {}", verified.archive_path.display());
                println!("files:      {}", verified.file_count);
                println!("bytes:      {}", verified.total_bytes);
                println!("sha256:     {}", verified.tarball_sha256);
            }
        },
        Command::Run {
            config,
            dry_run,
            liquidity_snapshot_url,
            quiet_startup,
        } => {
            let mut config = load_required_config(&config)?;
            if dry_run {
                config.dry_run = true;
            }
            let liquidity_link = liquidity_snapshot_url
                .map(StrategyLiquidityLink::http)
                .unwrap_or_else(StrategyLiquidityLink::disabled);
            app::run(config, liquidity_link, quiet_startup).await?;
        }
        Command::Liquidity {
            config,
            watch,
            output,
            interval_secs,
            interval_ms,
        } => {
            validate_liquidity_output_mode(watch, output)?;
            let config = load_required_config(&config)?;
            if watch {
                let refresh_interval_ms = interval_secs
                    .map(|secs| secs.saturating_mul(1_000))
                    .unwrap_or(interval_ms);
                match output {
                    LiquidityOutputMode::Text => {
                        runtime::watch_liquidity(config, refresh_interval_ms).await?
                    }
                    LiquidityOutputMode::JsonStream => {
                        runtime::watch_liquidity_json_stream(config, refresh_interval_ms).await?
                    }
                    LiquidityOutputMode::LatencyJsonStream => {
                        runtime::watch_liquidity_latency_json_stream(config, refresh_interval_ms)
                            .await?
                    }
                    LiquidityOutputMode::Json => unreachable!("validated above"),
                }
            } else {
                match output {
                    LiquidityOutputMode::Text => runtime::print_liquidity_once(config).await?,
                    LiquidityOutputMode::Json => runtime::print_liquidity_json_once(config).await?,
                    LiquidityOutputMode::JsonStream => {
                        anyhow::bail!("`--output json-stream` 只能与 `--watch` 一起使用")
                    }
                    LiquidityOutputMode::LatencyJsonStream => {
                        anyhow::bail!("`--output latency-json-stream` 只能与 `--watch` 一起使用")
                    }
                }
            }
        }
        Command::LiquidityServe {
            config,
            bind,
            interval_ms,
        } => {
            let config = load_required_config(&config)?;
            runtime::serve_liquidity(config, bind, interval_ms).await?;
        }
        Command::PolymarketProbability {
            config,
            asset_ids,
            output,
        } => {
            let config = load_required_config(&config)
                .with_context(|| format!("failed to load Polymarket config {config}"))?;
            app::run_polymarket_probability_collector(config, asset_ids, output).await?;
        }
        Command::CrossMarketProbabilityReport { config, path } => {
            let config = load_required_config(&config)?;
            let path = path.unwrap_or_else(|| {
                PathBuf::from(&config.cross_market_probability.signals_csv_path)
            });
            let report = cross_market_probability::build_report(&path)?;
            println!("{}", cross_market_probability::format_report(&report));
        }
        Command::TenMinutePricingReport {
            config,
            path,
            train_fraction,
            ece_bins,
            bootstrap_iterations,
            output_json,
        } => {
            let config = load_required_config(&config)?;
            let input_protocol =
                candidate_state::CandidateInputProtocol::from(&config.ten_minute_pricing);
            let expected_protocol_hash = candidate_state::candidate_protocol_hash(
                &config.ten_minute_candidate_mining,
                &input_protocol,
            );
            let path =
                path.unwrap_or_else(|| PathBuf::from(&config.ten_minute_pricing.markouts_path));
            let loaded = ten_minute_pricing::load_ten_minute_pricing_markouts_for_protocol(
                &path,
                config.ten_minute_pricing.max_markout_lag_ms,
                &config.ten_minute_candidate_mining.feature_version,
                &expected_protocol_hash,
            )?;
            let report = ten_minute_pricing::build_ten_minute_pricing_report(
                &loaded.accepted,
                ten_minute_pricing::TenMinutePricingReportConfig {
                    train_fraction,
                    ece_bins,
                    bootstrap_iterations,
                    ..Default::default()
                },
            )?;
            println!(
                "输入={} 接受={} 拒绝旧schema={} 迟到={} 不完整={} 合约冲突={}",
                loaded.input_rows,
                loaded.accepted.len(),
                loaded.rejected_legacy_schema,
                loaded.rejected_late,
                loaded.rejected_incomplete,
                loaded.rejected_inconsistent_contract
            );
            println!(
                "{}",
                ten_minute_pricing::format_ten_minute_pricing_report(&report)
            );
            let output_json = output_json.unwrap_or_else(|| {
                render_research_output_path(
                    &config.research_outputs.ten_minute_pricing_report_template,
                    None,
                    None,
                )
            });
            let output_json = ten_minute_pricing::write_ten_minute_pricing_report_compressed(
                &report,
                &output_json,
            )?;
            println!("10分钟定价研究 JSON.GZ 已写入 {}", output_json.display());
        }
        Command::TenMinuteM0Train {
            config,
            path,
            dataset_dir,
            internal_model,
            poly_model,
            validation_state,
            lead5m_dataset_dir,
            lead5m_model,
            lead5m_audit,
        } => {
            let config = load_required_config(&config)?;
            let m0 = &config.ten_minute_m0_probability;
            anyhow::ensure!(m0.enabled, "ten-minute M0 probability research is disabled");
            anyhow::ensure!(
                !m0.allow_paper && !m0.allow_live && !m0.auto_register,
                "ten-minute M0 probability training must remain research-only"
            );
            let input_protocol =
                candidate_state::CandidateInputProtocol::from(&config.ten_minute_pricing);
            let source_protocol_hash = candidate_state::candidate_protocol_hash(
                &config.ten_minute_candidate_mining,
                &input_protocol,
            );
            let canonical_dataset_training = dataset_dir.is_some();
            let canonical_dataset_dir = dataset_dir.clone();
            let (rows, eligible_internal_features, input_status) = if let Some(dataset_dir) =
                dataset_dir
            {
                let verified = ten_minute_m0_dataset::load_verified_m0_dataset(&dataset_dir)?;
                let blocked = M0InternalFeature::ALL
                    .into_iter()
                    .filter(|feature| !verified.eligible_internal_features.contains(feature))
                    .map(|feature| feature.name())
                    .collect::<Vec<_>>();
                let rows = ten_minute_m0_probability::training_rows_from_core_rows(
                    &verified.core,
                    m0.poly_quote_max_age_ms,
                )?;
                let status = format!(
                    "[M0训练数据] 规范数据集={} · 核心={} · 拒绝={} · 增强={} · 合格特征={} · 屏蔽={}",
                    verified.manifest.dataset_id,
                    verified.manifest.core_rows,
                    verified.manifest.rejected_rows,
                    verified.manifest.microstructure_rows,
                    verified.eligible_internal_features.len(),
                    if blocked.is_empty() {
                        "无".to_string()
                    } else {
                        blocked.join(",")
                    },
                );
                (rows, verified.eligible_internal_features, status)
            } else {
                let path =
                    path.unwrap_or_else(|| PathBuf::from(&config.ten_minute_pricing.markouts_path));
                let loaded = ten_minute_pricing::load_ten_minute_pricing_markouts_for_protocol(
                    &path,
                    config.ten_minute_pricing.max_markout_lag_ms,
                    &config.ten_minute_candidate_mining.feature_version,
                    &source_protocol_hash,
                )?;
                let dataset = ten_minute_m0_probability::build_m0_dataset(
                    &loaded,
                    &source_protocol_hash,
                    config.ten_minute_pricing.sample_capture_max_delay_ms,
                )?;
                let rows = ten_minute_m0_probability::training_rows_from_dataset(
                    &dataset,
                    m0.poly_quote_max_age_ms,
                )?;
                let status = format!(
                    "[M0训练] 输入={} · M0接受={} · 非M0={} · 重复={} · 上下文缺失={} · 协议拒绝={}",
                    dataset.summary.input_rows,
                    dataset.summary.accepted_events,
                    dataset.summary.rejected_non_m0,
                    dataset.summary.rejected_duplicate_event,
                    dataset.summary.rejected_missing_context,
                    dataset.summary.rejected_protocol_mismatch,
                );
                (
                    rows,
                    M0InternalFeature::ALL.into_iter().collect::<BTreeSet<_>>(),
                    status,
                )
            };
            let model_protocol_hash = m0.protocol_hash();
            let trained =
                ten_minute_m0_probability::train_m0_models_with_eligible_internal_features(
                    &rows,
                    &model_protocol_hash,
                    &ten_minute_m0_probability::M0TrainingConfig::default(),
                    &eligible_internal_features,
                )?;
            println!("{input_status}");
            println!(
                "{}",
                app::ten_minute_m0_cli::format_m0_candidate_audits(
                    "Internal",
                    &trained.internal_candidate_audits,
                )
            );
            if !trained.poly_candidate_audits.is_empty() {
                println!(
                    "{}",
                    app::ten_minute_m0_cli::format_m0_candidate_audits(
                        "Poly",
                        &trained.poly_candidate_audits,
                    )
                );
            }
            let Some(selected_internal) = trained.internal_model.as_ref() else {
                if let (Some(lead_dataset), Some(lead_model), Some(lead_audit)) = (
                    lead5m_dataset_dir.as_ref(),
                    lead5m_model.as_ref(),
                    lead5m_audit.as_ref(),
                ) {
                    let core_dataset = canonical_dataset_dir
                        .as_deref()
                        .context("Lead5m training requires --dataset-dir")?;
                    let lead =
                        ten_minute_m0_lead5m::train_and_publish_lead5m_with_optional_internal(
                            lead_dataset,
                            core_dataset,
                            None,
                            lead_model,
                            lead_audit,
                            &ten_minute_m0_lead5m::Lead5mTrainingConfigV1::default(),
                        )?;
                    print_lead5m_training_result(&lead, lead_model, lead_audit);
                }
                println!(
                    "[M0状态] 无胜出模型 · 未覆盖已有模型 · 继续积累真实样本 · Paper/Live 未修改"
                );
                return Ok(());
            };
            let volatility_low_upper = selected_internal
                .training_summary
                .volatility_low_upper
                .context("M0 training did not freeze the low volatility boundary")?;
            let volatility_mid_upper = selected_internal
                .training_summary
                .volatility_mid_upper
                .context("M0 training did not freeze the mid volatility boundary")?;
            let requirements = ten_minute_m0_validation::M0ValidationRequirements {
                min_future_events: m0.min_future_events,
                min_future_span_hours: m0.min_future_span_hours,
                min_events_per_session: m0.min_events_per_session,
                min_events_per_volatility_bucket: m0.min_events_per_volatility_bucket,
                min_high_confidence_events: m0.min_high_confidence_events,
                max_ece: m0.max_ece,
                ..Default::default()
            };
            let sealed_oos_report = ten_minute_m0_validation::evaluate_m0_future_oos(
                &trained.internal_sealed_oos,
                &trained.poly_sealed_oos,
                selected_internal.trained_through_ms,
                volatility_low_upper,
                volatility_mid_upper,
                &requirements,
            );
            let frozen_at_ms = chrono::Utc::now().timestamp_millis();
            let future_report = ten_minute_m0_validation::evaluate_m0_future_oos(
                &[],
                &[],
                frozen_at_ms,
                volatility_low_upper,
                volatility_mid_upper,
                &requirements,
            );
            let validation = ten_minute_m0_validation::M0ValidationStateV1 {
                schema_version: ten_minute_m0_validation::M0_VALIDATION_SCHEMA_VERSION.to_string(),
                protocol_hash: model_protocol_hash.clone(),
                internal_model_version: selected_internal.model_version.clone(),
                poly_model_version: trained
                    .poly_model
                    .as_ref()
                    .map(|model| model.model_version.clone()),
                frozen_at_ms,
                historical_evaluation_kind: if canonical_dataset_training {
                    ten_minute_m0_validation::M0HistoricalEvaluationKind::HistoricalChronologicalHoldout
                } else {
                    ten_minute_m0_validation::M0HistoricalEvaluationKind::SealedOos
                },
                sealed_oos_internal_events: trained.internal_sealed_oos.clone(),
                sealed_oos_poly_events: trained.poly_sealed_oos.clone(),
                sealed_oos_report,
                future_internal_events: Vec::new(),
                future_poly_events: Vec::new(),
                future_report,
            };
            let internal_model =
                internal_model.unwrap_or_else(|| PathBuf::from(&m0.internal_model_path));
            let poly_model = poly_model.unwrap_or_else(|| PathBuf::from(&m0.poly_model_path));
            let validation_state =
                validation_state.unwrap_or_else(|| PathBuf::from(&m0.validation_state_path));
            anyhow::ensure!(
                !research_paths_refer_same_location(&internal_model, &poly_model)?
                    && !research_paths_refer_same_location(&internal_model, &validation_state,)?
                    && !research_paths_refer_same_location(&poly_model, &validation_state)?,
                "M0 Internal, Poly, and validation artifact paths must be different"
            );
            if let (Some(lead_model), Some(lead_audit)) =
                (lead5m_model.as_ref(), lead5m_audit.as_ref())
            {
                for existing in [&internal_model, &poly_model, &validation_state] {
                    anyhow::ensure!(
                        !research_paths_refer_same_location(lead_model, existing)?
                            && !research_paths_refer_same_location(lead_audit, existing)?,
                        "Lead5m artifacts must not overlap existing M0 artifacts"
                    );
                }
                anyhow::ensure!(
                    !research_paths_refer_same_location(lead_model, lead_audit)?,
                    "Lead5m model and audit paths must be different"
                );
            }

            trading_system::alpha::validate_m0_model(selected_internal)?;
            if let Some(model) = &trained.poly_model {
                trading_system::alpha::validate_m0_model(model)?;
            }
            let _artifact_lock =
                microstructure_freeze::acquire_freeze_state_lock(&validation_state)?;
            ten_minute_m0_probability::persist_m0_model_atomic(
                &internal_model,
                selected_internal,
                M0ModelKind::Internal,
                &model_protocol_hash,
            )?;
            if let Some(model) = &trained.poly_model {
                ten_minute_m0_probability::persist_m0_model_atomic(
                    &poly_model,
                    model,
                    M0ModelKind::PolyChallenger,
                    &model_protocol_hash,
                )?;
            }
            ten_minute_m0_validation::persist_m0_validation_state_atomic(
                &validation_state,
                &validation,
                &model_protocol_hash,
            )?;

            if let (Some(lead_dataset), Some(lead_model), Some(lead_audit)) =
                (lead5m_dataset_dir, lead5m_model, lead5m_audit)
            {
                let core_dataset = canonical_dataset_dir
                    .as_deref()
                    .context("Lead5m training requires --dataset-dir")?;
                let lead = ten_minute_m0_lead5m::train_and_publish_lead5m(
                    &lead_dataset,
                    core_dataset,
                    selected_internal,
                    &lead_model,
                    &lead_audit,
                    &ten_minute_m0_lead5m::Lead5mTrainingConfigV1::default(),
                )?;
                print_lead5m_training_result(&lead, &lead_model, &lead_audit);
            }

            println!(
                "[M0 Internal] {}={} · Brier={:.6} · LogLoss={:.6} · ECE={:.6}",
                if canonical_dataset_training {
                    "历史时间留出"
                } else {
                    "sealed OOS"
                },
                validation.sealed_oos_report.internal.events,
                validation.sealed_oos_report.internal.brier,
                validation.sealed_oos_report.internal.log_loss,
                validation.sealed_oos_report.internal.ece,
            );
            if let Some(poly) = &validation.sealed_oos_report.poly_comparison {
                println!(
                    "[M0 Poly挑战] 配对={} · Internal Brier={:.6} · Poly Brier={:.6} · 增强={}",
                    poly.matched_events,
                    poly.internal_brier,
                    poly.poly_brier,
                    if poly.enhancement_useful {
                        "有证据"
                    } else {
                        "未证明"
                    },
                );
            } else {
                println!("[M0 Poly挑战] 样本不足，未生成候选模型");
            }
            println!(
                "[M0状态] 研究概率 · 冻结后未来样本 0/{} · Paper/Live 未修改",
                requirements.min_future_events
            );
            println!("Internal模型: {}", internal_model.display());
            println!("验证状态: {}", validation_state.display());
        }
        Command::TenMinuteM0Probability {
            config,
            once,
            interval_ms,
        } => {
            let config = load_required_config(&config)?;
            app::ten_minute_m0_cli::run_ten_minute_m0_probability_monitor(
                config.ten_minute_m0_probability,
                once,
                interval_ms,
            )
            .await?;
        }
        Command::PolyTwoLegReport {
            config,
            path,
            train_fraction,
            ece_bins,
            bootstrap_iterations,
            output_json,
        } => {
            let config = load_required_config(&config)?;
            let path =
                path.unwrap_or_else(|| PathBuf::from(&config.poly_two_leg_research.markouts_path));
            let loaded = poly_two_leg_report::load_poly_two_leg_markouts(&path)?;
            let report = poly_two_leg_report::build_poly_two_leg_report(
                &loaded.rows,
                &loaded.source_files,
                poly_two_leg_report::PolyTwoLegReportConfig {
                    train_fraction,
                    training_event_count: None,
                    ece_bins,
                    bootstrap_iterations,
                },
            )?;
            println!(
                "输入={} 接受={} 拒绝={} 来源文件={}",
                loaded.input_rows,
                loaded.rows.len(),
                loaded.rejected_rows,
                loaded.source_files.len()
            );
            println!(
                "{}",
                poly_two_leg_report::format_poly_two_leg_report(&report)
            );
            let output_json = output_json.unwrap_or_else(|| {
                render_research_output_path(
                    &config.research_outputs.poly_two_leg_report_template,
                    None,
                    None,
                )
            });
            let budget_root = output_json
                .parent()
                .unwrap_or_else(|| Path::new("artifacts/research_runs"));
            let output_json = poly_two_leg_report::write_poly_two_leg_report_compressed(
                &report,
                &output_json,
                budget_root,
                config.storage.research_budget_bytes,
            )?;
            println!("两腿概率研究 JSON.GZ 已写入 {}", output_json.display());
        }
        Command::CrossMarketFusionUpdate {
            config,
            path,
            dataset,
            window_id,
            window_start_ms,
            window_end_ms,
            finalized_at_ms,
            state_path,
            output_json,
        } => {
            let config = load_required_config(&config)?;
            let governance = &config.poly_two_leg_research.governance;
            anyhow::ensure!(
                governance.enabled,
                "cross-market fusion governance is disabled"
            );
            anyhow::ensure!(
                !governance.auto_register_paper && !governance.auto_register_live,
                "automatic Paper or Live registration is forbidden"
            );
            let path =
                path.unwrap_or_else(|| PathBuf::from(&config.poly_two_leg_research.markouts_path));
            let loaded = poly_two_leg_report::load_poly_two_leg_markouts(&path)?;
            let window_rows = loaded
                .rows
                .iter()
                .filter(|row| {
                    row.sample_time_ms >= window_start_ms && row.sample_time_ms < window_end_ms
                })
                .cloned()
                .collect::<Vec<_>>();
            let expected_event_ids = complete_timed_poly_event_ids(
                &window_rows,
                &expected_poly_two_leg_event_ids(window_start_ms, window_end_ms)?,
            );
            anyhow::ensure!(
                !expected_event_ids.is_empty(),
                "fusion window has no complete timely event phases"
            );
            let rows = window_rows
                .into_iter()
                .filter(|row| row.timely && expected_event_ids.contains(&row.event_cluster_id))
                .collect::<Vec<_>>();
            let observations = rows
                .iter()
                .filter_map(|row| {
                    parse_sample_phase(&row.sample_phase).map(|phase| {
                        cross_market_fusion_state::FusionGovernanceObservation {
                            event_id: row.event_cluster_id.clone(),
                            sample_time_ms: row.sample_time_ms,
                            phase,
                        }
                    })
                })
                .collect::<Vec<_>>();
            anyhow::ensure!(
                observations.len() == rows.len(),
                "fusion window contains an unsupported sample phase"
            );
            let mut versions = cross_market_fusion_state::FusionVersionBinding {
                markov_model_version: single_channel_version(&rows, |row| {
                    &row.markov_model_version
                }),
                binance_model_version: single_channel_version(&rows, |row| {
                    &row.binance_model_version
                }),
                fusion_model_version: single_channel_version(&rows, |row| {
                    &row.fusion_model_version
                }),
                feature_version: "poly-two-leg-context-v3-anchor".to_string(),
                time_protocol_version: "poly-two-leg-time-v1".to_string(),
                payout_version: "event-contract-0.8--1.v1".to_string(),
                sample_schema_version: "poly_two_leg_sample.v2".to_string(),
                markout_schema_version: "poly_two_leg_markout.v2".to_string(),
            };
            let state_path = state_path.unwrap_or_else(|| PathBuf::from(&governance.state_path));
            let _state_lock = cross_market_fusion_state::acquire_fusion_state_lock(&state_path)?;
            let mut state = cross_market_fusion_state::load_fusion_state(&state_path)?;
            let dataset = match dataset {
                FusionDatasetArg::Auto => {
                    if matches!(
                        state.stage,
                        cross_market_fusion_state::FusionGovernanceStage::CollectingCalibration
                            | cross_market_fusion_state::FusionGovernanceStage::MarkovFrozen
                            | cross_market_fusion_state::FusionGovernanceStage::FusionTraining
                    ) {
                        cross_market_fusion_state::FusionDataset::Calibration
                    } else {
                        cross_market_fusion_state::FusionDataset::FutureValidation
                    }
                }
                FusionDatasetArg::Calibration => {
                    cross_market_fusion_state::FusionDataset::Calibration
                }
                FusionDatasetArg::FutureValidation => {
                    cross_market_fusion_state::FusionDataset::FutureValidation
                }
            };
            if dataset == cross_market_fusion_state::FusionDataset::Calibration
                && let Some(binding) = &state.version_binding
            {
                versions.markov_model_version = binding.markov_model_version.clone();
                versions.binance_model_version = binding.binance_model_version.clone();
                versions.fusion_model_version = binding.fusion_model_version.clone();
            }
            let mut calibration_ids = state
                .calibration_events
                .keys()
                .cloned()
                .collect::<BTreeSet<_>>();
            let mut validation_ids = state.validation_events.clone();
            match dataset {
                cross_market_fusion_state::FusionDataset::Calibration => {
                    calibration_ids.extend(expected_event_ids.iter().cloned());
                }
                cross_market_fusion_state::FusionDataset::FutureValidation => {
                    validation_ids.extend(expected_event_ids.iter().cloned());
                }
            }
            let evidence = if dataset == cross_market_fusion_state::FusionDataset::FutureValidation
            {
                anyhow::ensure!(
                    !calibration_ids.is_empty() && !validation_ids.is_empty(),
                    "future validation requires frozen calibration and future event IDs"
                );
                let mut governance_rows = loaded
                    .rows
                    .iter()
                    .filter(|row| {
                        calibration_ids.contains(&row.event_cluster_id)
                            || validation_ids.contains(&row.event_cluster_id)
                    })
                    .cloned()
                    .collect::<Vec<_>>();
                if let Ok(markov) = trading_system::alpha::load_frozen_poly_markov_model(Path::new(
                    &config.poly_two_leg_research.markov_model_path,
                )) {
                    cross_market_fusion_training::replay_prior_poly_projections(
                        &mut governance_rows,
                        &markov,
                    );
                }
                let calibration_through_ms = governance_rows
                    .iter()
                    .filter(|row| calibration_ids.contains(&row.event_cluster_id))
                    .map(|row| row.target_markout_ms)
                    .max()
                    .context("calibration rows are missing from the fusion report")?;
                let validation_from_ms = governance_rows
                    .iter()
                    .filter(|row| validation_ids.contains(&row.event_cluster_id))
                    .map(|row| row.sample_time_ms)
                    .min()
                    .context("future rows are missing from the fusion report")?;
                anyhow::ensure!(
                    calibration_through_ms < validation_from_ms,
                    "fusion calibration settlement is not strictly prior to future validation"
                );
                let research_report = poly_two_leg_report::build_poly_two_leg_report(
                    &governance_rows,
                    &loaded.source_files,
                    poly_two_leg_report::PolyTwoLegReportConfig {
                        train_fraction: 0.0,
                        training_event_count: Some(calibration_ids.len()),
                        ece_bins: 10,
                        bootstrap_iterations: 2_000,
                    },
                )?;
                Some(cross_market_fusion_state::FusionValidationEvidence {
                    eligible_fused_events: research_report.fused_metrics.independent_events,
                    eligible_action_events: research_report.actionable_events,
                    eligible_complete_windows: research_report.two_hour_windows,
                    fused_ece: research_report.fused_metrics.ece,
                    fused_brier: research_report.fused_metrics.brier,
                    benchmark_brier: BTreeMap::from_iter(
                        [
                            research_report
                                .poly_metrics
                                .brier
                                .map(|value| ("poly_only".to_string(), value)),
                            research_report
                                .binance_metrics
                                .brier
                                .map(|value| ("binance_only".to_string(), value)),
                            research_report
                                .base_rate_metrics
                                .brier
                                .map(|value| ("base_rate".to_string(), value)),
                            research_report
                                .logistic_metrics
                                .brier
                                .map(|value| ("logistic".to_string(), value)),
                        ]
                        .into_iter()
                        .flatten(),
                    ),
                    event_payoff_ev_ci_lower_r: research_report.condition_ev_ci_lower_r,
                    edge_vs_baseline_ci_lower_r: research_report.edge_ci_lower_r,
                    positive_edge_window_ratio: research_report.positive_edge_window_ratio,
                    drift_detected: channel_versions_are_mixed(&rows),
                })
            } else {
                None
            };
            let update = cross_market_fusion_state::FusionWindowUpdate {
                window_id,
                window_start_ms,
                window_end_ms,
                finalized_at_ms,
                dataset,
                expected_event_ids,
                observations,
                evidence,
                versions,
            };
            let mut report =
                cross_market_fusion_state::apply_fusion_window(&mut state, governance, &update)?;
            if report.stage == cross_market_fusion_state::FusionGovernanceStage::MarkovFrozen {
                let calibration_rows = loaded
                    .rows
                    .iter()
                    .filter(|row| state.calibration_events.contains_key(&row.event_cluster_id))
                    .cloned()
                    .collect::<Vec<_>>();
                let readiness = cross_market_fusion_training::cross_market_model_suite_readiness(
                    &calibration_rows,
                    0.70,
                )?;
                if !readiness.blockers.is_empty() {
                    println!(
                        "[融合训练][等待] Markov原始事件={} | Fusion完整事件={} | blockers={}",
                        readiness.raw_complete_events,
                        readiness.fusion_complete_events,
                        readiness.blockers.join(";")
                    );
                    report = cross_market_fusion_state::wait_for_fusion_training_inputs(
                        &mut state,
                        readiness.blockers,
                    )?;
                } else {
                    let suite = cross_market_fusion_training::train_cross_market_model_suite(
                        &calibration_rows,
                        0.70,
                    )?;
                    cross_market_fusion_training::persist_cross_market_model_suite(
                        &suite,
                        Path::new(&config.poly_two_leg_research.markov_model_path),
                        Path::new(&config.poly_two_leg_research.fusion_model_path),
                    )?;
                    let binance_model_version =
                        single_channel_version(&calibration_rows, |row| &row.binance_model_version);
                    anyhow::ensure!(
                        binance_model_version != "unavailable"
                            && !binance_model_version.starts_with("mixed:"),
                        "calibration rows do not bind one frozen Binance fair model"
                    );
                    report = cross_market_fusion_state::activate_frozen_fusion_models(
                        &mut state,
                        suite.markov.model_version.clone(),
                        binance_model_version,
                        suite.fusion.model_version.clone(),
                    )?;
                    println!(
                        "[融合训练] Markov事件={} | Fusion事件={} | models=Research-only",
                        suite.markov_training_events, suite.fusion_training_events
                    );
                }
            }
            cross_market_fusion_state::persist_fusion_state_atomic(&state_path, &state)?;
            if let Some(output_json) = output_json {
                cross_market_fusion_state::persist_fusion_report_atomic(&output_json, &report)?;
            }
            println!(
                "[融合治理] stage={:?} | calibration={} | future={} | windows={} | Paper/Live=false | blockers={}",
                report.stage,
                report.calibration_events,
                report.validation_events,
                report.complete_validation_windows,
                if report.blockers.is_empty() {
                    "none".to_string()
                } else {
                    report.blockers.join(";")
                }
            );
        }
        Command::TenMinuteCandidateUpdate {
            config,
            path,
            window_id,
            window_start_ms,
            window_end_ms,
            finalized_at_ms,
            state_path,
            output_json,
        } => {
            let config = load_required_config(&config)?;
            anyhow::ensure!(
                config.ten_minute_candidate_mining.enabled,
                "ten-minute candidate mining is disabled"
            );
            anyhow::ensure!(
                !config.ten_minute_candidate_mining.auto_register_paper
                    && !config.ten_minute_candidate_mining.auto_register_live,
                "automatic Paper or Live registration is forbidden"
            );
            let input_protocol =
                candidate_state::CandidateInputProtocol::from(&config.ten_minute_pricing);
            let expected_protocol_hash = candidate_state::candidate_protocol_hash(
                &config.ten_minute_candidate_mining,
                &input_protocol,
            );
            let path =
                path.unwrap_or_else(|| PathBuf::from(&config.ten_minute_pricing.markouts_path));
            let loaded = ten_minute_pricing::load_ten_minute_pricing_markouts_for_protocol(
                &path,
                config.ten_minute_pricing.max_markout_lag_ms,
                &config.ten_minute_candidate_mining.feature_version,
                &expected_protocol_hash,
            )?;
            let observations = loaded
                .accepted
                .iter()
                .filter(|record| {
                    record.sample_time_ms >= window_start_ms
                        && record.sample_time_ms < window_end_ms
                })
                .filter_map(candidate_features::observation_from_record)
                .collect::<Vec<_>>();
            anyhow::ensure!(
                !observations.is_empty(),
                "ten-minute candidate window contains no complete typed observations"
            );
            let window = candidate_state::CandidateWindowUpdate {
                window_id,
                window_start_ms,
                window_end_ms,
                finalized_at_ms,
                observations,
            };
            let state_path = state_path
                .unwrap_or_else(|| PathBuf::from(&config.ten_minute_candidate_mining.state_path));
            let output_json = output_json.unwrap_or_else(|| {
                render_research_output_path(
                    &config.ten_minute_candidate_mining.report_template,
                    Some(window_start_ms),
                    Some(window_end_ms),
                )
            });
            anyhow::ensure!(
                !research_paths_refer_same_location(&state_path, &output_json)?,
                "candidate state path and report path must be different"
            );
            let fair_model_path =
                PathBuf::from(&config.ten_minute_candidate_mining.fair_model_path);
            anyhow::ensure!(
                !research_paths_refer_same_location(&state_path, &fair_model_path)?
                    && !research_paths_refer_same_location(&output_json, &fair_model_path)?,
                "candidate state, report, and fair-model paths must be different"
            );
            let _state_lock = microstructure_freeze::acquire_freeze_state_lock(&state_path)?;
            let mut state = candidate_state::load_candidate_state(&state_path)?;
            let update = candidate_state::apply_candidate_window(
                &mut state,
                &config.ten_minute_candidate_mining,
                &input_protocol,
                &window,
            )?;
            candidate_state::persist_candidate_state_atomic(&state_path, &state)?;
            if let Some(model) = &state.fair_model {
                candidate_state::persist_fair_model_atomic(&fair_model_path, model)?;
            }

            let candidate_summaries = state
                .candidates
                .values()
                .map(|candidate| {
                    serde_json::json!({
                        "id": &candidate.id,
                        "status": candidate.status,
                        "frozen_at_ms": candidate.frozen_at_ms,
                        "signature": &candidate.signature,
                        "discovery": &candidate.discovery_at_freeze,
                        "validation": &candidate.validation,
                    })
                })
                .collect::<Vec<_>>();
            let report = serde_json::json!({
                "schema_version": candidate_state::CANDIDATE_STATE_SCHEMA_VERSION,
                "protocol_hash": &state.protocol_hash,
                "governance_policy_hash": &state.governance_policy_hash,
                "generated_at_ms": finalized_at_ms,
                "window": {
                    "id": window.window_id,
                    "start_ms": window_start_ms,
                    "end_ms": window_end_ms,
                    "finalized_at_ms": finalized_at_ms,
                    "observations": window.observations.len(),
                },
                "input": {
                    "rows": loaded.input_rows,
                    "accepted": loaded.accepted.len(),
                    "rejected_legacy_schema": loaded.rejected_legacy_schema,
                    "rejected_late": loaded.rejected_late,
                    "rejected_incomplete": loaded.rejected_incomplete,
                    "rejected_inconsistent_contract": loaded.rejected_inconsistent_contract,
                    "rejected_protocol_mismatch": loaded.rejected_protocol_mismatch,
                "rejected_settlement_source": loaded.rejected_settlement_source,
                },
                "update": &update,
                "bins": &state.bins,
                "fair_model": &state.fair_model,
                "model_validation": &update.model_validation,
                "drift": &state.drift,
                "discovery_count": state.discoveries.len(),
                "candidates": candidate_summaries,
                "paper_live_unchanged": true,
            });
            candidate_state::persist_candidate_report_atomic(&output_json, &report)?;
            let sessions = &update.calibration_readiness.session_events;
            let model_status = match (
                &state.fair_model,
                &update.model_validation,
                &update.fair_model_training_error,
            ) {
                (_, _, Some(_)) => "TrainingError",
                (Some(model), _, _) if model.shadow_actionable => "Actionable",
                (Some(_), _, _) => "Validating",
                (None, _, _) => "Provisional",
            };
            println!(
                "[TMP] window={} | calibration={}/{} span={:.1}/{}h sessions=A{}/E{}/U{} | model={} drift={:?} | tested={} frozen={} candidates={} | Paper/Live=unchanged | report={}",
                update.window_id,
                update.calibration_events,
                config.ten_minute_candidate_mining.calibration_min_events,
                update.calibration_readiness.span_hours,
                config
                    .ten_minute_candidate_mining
                    .calibration_min_span_hours,
                sessions
                    .get(&MarketSession::Asia)
                    .copied()
                    .unwrap_or_default(),
                sessions
                    .get(&MarketSession::Europe)
                    .copied()
                    .unwrap_or_default(),
                sessions
                    .get(&MarketSession::Us)
                    .copied()
                    .unwrap_or_default(),
                model_status,
                update.drift.status,
                update.tested_candidates,
                update.newly_frozen.len(),
                update.candidate_count,
                output_json.display()
            );
        }
        Command::Backtest {
            config,
            limit,
            horizons,
            entry_mode,
        } => {
            let config = load_required_config(&config)?;
            let report = backtest::run_recent_binance_backtest_with_entry_mode(
                &config,
                limit,
                horizons,
                entry_mode.into(),
            )
            .await?;
            println!("{}", backtest::format_backtest_report(&report));
        }
        Command::Optimize {
            config,
            limit,
            min_samples,
            min_win_rate,
        } => {
            let config = load_required_config(&config)?;
            let backtest_report = backtest::run_recent_binance_backtest_with_entry_mode(
                &config,
                limit,
                vec![SETTLEMENT_HORIZON_MINUTES],
                BacktestEntryMode::ScanClose,
            )
            .await?;
            println!("{}", backtest::format_backtest_report(&backtest_report));
            let optimization_config = optimization::OptimizationConfig {
                min_samples,
                min_net_win_rate: min_win_rate,
                min_payout_expectancy: 0.0,
            };
            let optimization_report =
                optimization::optimize_report(&backtest_report, optimization_config);
            println!(
                "{}",
                optimization::format_optimization_report(&optimization_report, optimization_config)
            );
        }
        Command::Ruleset { command } => match command {
            RulesetCommand::Validate {
                config,
                limit,
                min_samples,
                min_win_rate,
                cache_dir,
                refresh_cache,
            } => {
                let config = load_required_config(&config)?;
                let backtest_report =
                    backtest::run_recent_binance_backtest_with_entry_mode_and_cache(
                        &config,
                        limit,
                        vec![SETTLEMENT_HORIZON_MINUTES],
                        BacktestEntryMode::ScanClose,
                        Some(backtest::BacktestCacheOptions {
                            cache_dir: cache_dir.clone(),
                            refresh: refresh_cache,
                        }),
                    )
                    .await?;
                println!("{}", backtest::format_backtest_report(&backtest_report));
                let ruleset_config = ruleset::RulesetConfig {
                    min_samples,
                    min_win_rate,
                    min_payout_expectancy: 0.0,
                };
                let ruleset_report =
                    ruleset::validate_rulesets(&backtest_report, ruleset_config.clone());
                println!(
                    "{}",
                    ruleset::format_ruleset_report(&ruleset_report, &ruleset_config)
                );
            }
        },
        Command::RiskReport {
            source,
            path,
            output,
            config,
        } => {
            if source != "paper" {
                anyhow::bail!("risk-report 当前只支持 --source paper");
            }
            let config = load_required_config(&config)?;
            let path = path
                .unwrap_or_else(|| PathBuf::from(&config.alert.alpha_paper_settlement_csv_path));
            let outcomes = risk_report::load_paper_outcomes_from_csv(&path)?;
            let report = risk_report::format_strategy_risk_report(&outcomes);
            println!("{report}");
            println!("{}", risk_report::format_r2s_hq_diagnostic_report(&path)?);
            let output = output.unwrap_or_else(|| {
                risk_report::default_risk_report_output_path(
                    &PathBuf::from(&config.risk_reporting.artifacts_dir),
                    chrono::Utc::now(),
                )
            });
            risk_report::write_strategy_risk_report(&outcomes, &output)?;
            println!("风险报告已写入 {}", output.display());
        }
        Command::Governance { command } => match command {
            GovernanceCommand::Evaluate {
                config,
                paper_csv,
                min_samples,
                min_win_rate,
                min_expectancy_r,
                max_losing_streak,
            } => {
                let config = load_required_config(&config)?;
                let paper_csv = paper_csv.unwrap_or_else(|| {
                    PathBuf::from(&config.alert.alpha_paper_settlement_csv_path)
                });
                let outcomes = risk_report::load_paper_outcomes_from_csv(&paper_csv)?;
                let thresholds = GovernanceThresholds {
                    min_samples: min_samples.unwrap_or(config.governance.min_paper_samples),
                    min_win_rate: min_win_rate.unwrap_or(config.governance.min_win_rate),
                    min_expectancy_r: min_expectancy_r
                        .unwrap_or(config.governance.min_expectancy_r),
                    max_losing_streak: max_losing_streak
                        .unwrap_or(config.governance.max_losing_streak),
                    demote_after_failures: config.governance.demote_after_failures,
                };
                let report =
                    governance::format_governance_evaluation(&config.alpha, &outcomes, &thresholds);
                println!("{report}");
            }
        },
        Command::Slo { command } => match command {
            SloCommand::Report { input, feed } => {
                let observations = slo::load_feed_observations_jsonl(&input)?;
                let summary = slo::summarize_feed_slo(feed, &observations);
                println!("{}", serde_json::to_string_pretty(&summary)?);
            }
        },
        Command::Replay { command } => match command {
            ReplayCommand::Verify {
                input,
                decision_receive_time_ms,
            } => {
                let mut events = replay::load_replay_events_jsonl(&input)?;
                replay::sort_replay_events(&mut events);
                replay::verify_no_future_inputs(decision_receive_time_ms, &events)?;
                println!(
                    "replay verify ok | events={} | decision_receive_time_ms={}",
                    events.len(),
                    decision_receive_time_ms
                );
            }
        },
        Command::OpsReport {
            config,
            paper_csv,
            slo_dir,
        } => {
            let config = load_required_config(&config)?;
            let paper_csv = paper_csv
                .unwrap_or_else(|| PathBuf::from(&config.alert.alpha_paper_settlement_csv_path));
            let slo_dir = slo_dir.unwrap_or_else(|| PathBuf::from(&config.slo.artifacts_dir));
            let outcomes = risk_report::load_paper_outcomes_from_csv(&paper_csv)?;
            let slo_summaries = ops_report::load_slo_summaries_from_dir(&slo_dir)?;
            let thresholds = GovernanceThresholds {
                min_samples: config.governance.min_paper_samples,
                min_win_rate: config.governance.min_win_rate,
                min_expectancy_r: config.governance.min_expectancy_r,
                max_losing_streak: config.governance.max_losing_streak,
                demote_after_failures: config.governance.demote_after_failures,
            };
            let report = ops_report::build_ops_report(ops_report::OpsReportInput {
                outcomes,
                slo_summaries,
                thresholds,
            });
            println!("{}", ops_report::format_ops_report(&report));
        }
        Command::SettlementTrace {
            id,
            config,
            database,
            json,
        } => {
            let (database, busy_timeout_ms) = if let Some(database) = database {
                (database, Config::default().settlement.busy_timeout_ms)
            } else {
                let config = load_required_config(&config)?;
                (
                    PathBuf::from(&config.settlement.database_path),
                    config.settlement.busy_timeout_ms,
                )
            };
            let store = SqliteSettlementStore::open(&database, busy_timeout_ms)?;
            let report = load_trace(&store, &id)?;
            if json {
                println!("{}", serde_json::to_string_pretty(&report)?);
            } else {
                println!("{}", format_trace(&report));
            }
        }
        Command::TenMinuteM0BuildDataset {
            config,
            settlement_db,
            markouts,
            microstructure_samples,
            depth_behavior,
            depth_delta,
            depth_compact_root,
            output_dir,
            dataset_id,
            cutoff_ms,
        } => {
            let config = load_required_config(&config)?;
            let cutoff_ms = cutoff_ms.unwrap_or_else(|| chrono::Utc::now().timestamp_millis());
            let settlement_db =
                settlement_db.unwrap_or_else(|| PathBuf::from(&config.settlement.database_path));
            let markouts =
                markouts.unwrap_or_else(|| PathBuf::from(&config.ten_minute_pricing.markouts_path));
            let microstructure_samples = microstructure_samples.unwrap_or_else(|| {
                PathBuf::from(&config.alert.microstructure_state_samples_csv_path)
            });
            let depth_behavior = depth_behavior
                .unwrap_or_else(|| PathBuf::from(&config.alert.depth_behavior_windows_csv_path));
            let depth_delta = depth_delta
                .unwrap_or_else(|| PathBuf::from(&config.alert.depth_delta_tape_csv_path));
            let explicit_depth_compact_root = depth_compact_root.is_some();
            let depth_compact_root = depth_compact_root.unwrap_or_else(|| {
                PathBuf::from(&config.microstructure_samples.depth_compact_archive_root)
            });
            let output_dir = output_dir.unwrap_or_else(|| PathBuf::from("artifacts/research_runs"));
            let dataset_id =
                dataset_id.unwrap_or_else(|| format!("ten_minute_m0_dataset_{cutoff_ms}"));
            let input_protocol =
                candidate_state::CandidateInputProtocol::from(&config.ten_minute_pricing);
            let protocol_hash = candidate_state::candidate_protocol_hash(
                &config.ten_minute_candidate_mining,
                &input_protocol,
            );
            let admission = ten_minute_m0_dataset::M0CoreAdmissionConfigV1 {
                expected_adapter_version: "ten_minute_pricing_adapter.v1".to_string(),
                expected_payload_version: "ten_minute_pricing_payload.v1".to_string(),
                expected_result_version: "ten_minute_pricing_result.v1".to_string(),
                expected_feature_version: config
                    .ten_minute_candidate_mining
                    .feature_version
                    .clone(),
                expected_protocol_hash: protocol_hash,
                expected_price_protocol: "first-post-boundary-agg-trade.v1".to_string(),
                sample_capture_max_delay_ms: config.ten_minute_pricing.sample_capture_max_delay_ms,
                max_settlement_lag_ms: config.ten_minute_pricing.max_markout_lag_ms,
            };
            let snapshot = ten_minute_m0_dataset::load_core_sqlite_snapshot(
                &settlement_db,
                cutoff_ms,
                &admission,
            )?;
            anyhow::ensure!(!snapshot.accepted.is_empty(), "M0 core snapshot is empty");
            let reconciliation = ten_minute_m0_dataset::reconcile_m0_core_with_markouts(
                &snapshot.accepted,
                &markouts,
                cutoff_ms,
                &admission,
            )?;
            anyhow::ensure!(
                reconciliation.conflicts.is_empty(),
                "M0 SQLite/CSV reconciliation has {} conflicts",
                reconciliation.conflicts.len()
            );
            let lower_ms = snapshot
                .accepted
                .first()
                .map(|row| row.sample_time_ms.saturating_sub(120_000))
                .unwrap_or(cutoff_ms);
            if explicit_depth_compact_root {
                anyhow::ensure!(
                    depth_compact_root.is_dir(),
                    "explicit compact depth root does not exist: {}",
                    depth_compact_root.display()
                );
            }
            let use_compact_depth = depth_compact_root.is_dir();
            let microstructure = if use_compact_depth {
                let range = trading_system::liquidity::depth_compact_archive::load_compact_depth_range(
                    &depth_compact_root,
                    &config.futures_pair,
                    lower_ms,
                    cutoff_ms,
                )?;
                println!(
                    "[M0盘口源] compact.v1 · 秒={} / {} · 缺失={} · finalized={} · staging={} · 质量={:?}",
                    range.coverage.observed_seconds,
                    range.coverage.requested_seconds,
                    range.coverage.missing_seconds,
                    range.coverage.finalized_partitions,
                    range.coverage.staging_partitions,
                    range.coverage.quality,
                );
                snapshot
                    .accepted
                    .iter()
                    .map(|row| {
                        ten_minute_m0_dataset::aggregate_compact_causal_microstructure(
                            row,
                            &range.rows,
                        )
                    })
                    .collect::<anyhow::Result<Vec<_>>>()?
            } else {
                let source = ten_minute_m0_dataset::load_microstructure_source_files(
                    &depth_delta,
                    &depth_behavior,
                    &microstructure_samples,
                    lower_ms,
                    cutoff_ms,
                )?;
                snapshot
                    .accepted
                    .iter()
                    .map(|row| ten_minute_m0_dataset::aggregate_causal_microstructure(row, &source))
                    .collect::<anyhow::Result<Vec<_>>>()?
            }
                .into_iter()
                .filter(|row| {
                    row.windows.values().any(|window| {
                        window.depth_row_count > 0
                            || window.behavior_row_count > 0
                            || window.state_row_count > 0
                    })
                })
                .collect::<Vec<_>>();
            let all_observations =
                ten_minute_m0_dataset::core_feature_observations(&snapshot.accepted)?;
            let training_len = (all_observations.len() * 60 / 100).max(1);
            let feature_audit = ten_minute_m0_dataset::audit_feature_eligibility(
                &all_observations[..training_len],
                &ten_minute_m0_dataset::M0DatasetQualityConfigV1::default(),
            )?;
            let result = ten_minute_m0_dataset::write_m0_dataset_artifacts(
                &output_dir,
                &ten_minute_m0_dataset::M0DatasetArtifactsInputV1 {
                    dataset_id,
                    core_snapshot: snapshot,
                    microstructure,
                    feature_audit,
                    reconciliation,
                },
            )?;
            println!(
                "[M0数据集] 核心={} · 拒绝={} · 增强={} · 对账={} · 输出 {}",
                result.manifest.core_rows,
                result.manifest.rejected_rows,
                result.manifest.microstructure_rows,
                result.manifest.core_rows,
                result.output_dir.display()
            );
        }
        Command::TenMinuteM0BuildLead5mDataset {
            core_dataset_dir,
            poly_markouts,
            output_dir,
            dataset_id,
            max_capture_delay_ms,
            max_quote_age_ms,
        } => {
            let result = ten_minute_m0_lead5m::build_lead5m_dataset(
                &core_dataset_dir,
                &poly_markouts,
                &output_dir,
                &ten_minute_m0_lead5m::Lead5mDatasetBuildConfigV1 {
                    dataset_id,
                    max_capture_delay_ms,
                    max_quote_age_ms,
                },
            )?;
            println!(
                "[Lead5m数据集] 核心={} · 纳入={} · 拒绝={} · parser拒绝={} · 输出 {}",
                result.audit.core_rows,
                result.audit.admitted_rows,
                result.audit.rejected_events,
                result.audit.source_parser_rejected_rows,
                result.output_dir.display(),
            );
            for (reason, count) in &result.audit.rejection_counts {
                println!("  - {reason:?}: {count}");
            }
            println!("[状态] 研究数据集 · Lead5m 与十分钟 Poly 分离 · 未接入 Paper/Live");
        }
        Command::TenMinuteM0Lead5mOos { command } => match command {
            TenMinuteM0Lead5mOosCommand::Init {
                reference_dataset_dir,
                poly_markouts,
                output_dir,
                freeze_at_ms,
                max_spread,
            } => {
                ten_minute_m0_lead5m_oos::initialize_lead5m_future_oos(
                    &reference_dataset_dir,
                    &poly_markouts,
                    &output_dir,
                    freeze_at_ms.unwrap_or_else(|| chrono::Utc::now().timestamp_millis()),
                    max_spread,
                    &ten_minute_m0_lead5m_oos::Lead5mFutureRequirementsV1::default(),
                )?;
                println!(
                    "{}",
                    app::ten_minute_m0_lead5m_oos_cli::format_lead5m_future_files(&output_dir)?
                );
            }
            TenMinuteM0Lead5mOosCommand::Update {
                poly_markouts,
                output_dir,
            } => {
                let result = ten_minute_m0_lead5m_oos::update_lead5m_future_oos(
                    &poly_markouts,
                    &output_dir,
                )?;
                println!(
                    "{}",
                    app::ten_minute_m0_lead5m_oos_cli::format_lead5m_future_report(
                        &result.state,
                        &result.report,
                    )
                );
            }
            TenMinuteM0Lead5mOosCommand::Status {
                output_dir,
                watch,
                interval_ms,
            } => {
                app::ten_minute_m0_lead5m_oos_cli::run_lead5m_future_status(
                    &output_dir,
                    watch,
                    interval_ms,
                )
                .await?;
            }
        },
        Command::SettlementCheck {
            config,
            database,
            json,
        } => {
            let (database, busy_timeout_ms) = if let Some(database) = database {
                (database, Config::default().settlement.busy_timeout_ms)
            } else {
                let config = load_required_config(&config)?;
                (
                    PathBuf::from(&config.settlement.database_path),
                    config.settlement.busy_timeout_ms,
                )
            };
            let store = SqliteSettlementStore::open(&database, busy_timeout_ms)?;
            let quick_check = store.integrity_check()?;
            if json {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&serde_json::json!({
                        "database": database,
                        "quick_check": quick_check,
                    }))?
                );
            } else {
                println!("SETTLEMENT INTEGRITY CHECK");
                println!("database={}", database.display());
                println!("quick_check={quick_check}");
            }
        }
        Command::SettlementMaintain {
            config,
            database,
            retention_days,
            batch_size,
            compact,
        } => {
            anyhow::ensure!(retention_days > 0, "--retention-days must be positive");
            anyhow::ensure!(batch_size > 0, "--batch-size must be positive");
            let (database, busy_timeout_ms) = if let Some(database) = database {
                (database, Config::default().settlement.busy_timeout_ms)
            } else {
                let config = load_required_config(&config)?;
                (
                    PathBuf::from(&config.settlement.database_path),
                    config.settlement.busy_timeout_ms,
                )
            };
            let retention_ms = retention_days
                .checked_mul(86_400_000)
                .and_then(|value| i64::try_from(value).ok())
                .context("--retention-days is too large")?;
            let cutoff_ms = chrono::Utc::now()
                .timestamp_millis()
                .saturating_sub(retention_ms);
            let database_bytes = std::fs::metadata(&database)
                .with_context(|| format!("failed to stat {}", database.display()))?
                .len();

            println!("SETTLEMENT OFFLINE MAINTENANCE");
            println!("database={}", database.display());
            println!("requirement=stop all live services before running this command");
            if compact {
                println!(
                    "compact=enabled required_free_bytes_at_least={} (approximately current database size)",
                    database_bytes
                );
            } else {
                println!("compact=disabled (VACUUM will not run)");
            }

            let mut maintenance = SettlementMaintenance::open(&database, busy_timeout_ms)?;
            let indexes = maintenance.prepare_indexes()?;
            println!("indexes_created={}", indexes.created.join(","));

            let mut store = SqliteSettlementStore::open(&database, busy_timeout_ms)?;
            let mut tasks_deleted = 0_u64;
            let mut shadow_comparisons_deleted = 0_u64;
            loop {
                let batch = store.cleanup_acknowledged_before(cutoff_ms, batch_size)?;
                anyhow::ensure!(
                    !batch.skipped_missing_indexes,
                    "retention indexes are unavailable after offline preparation"
                );
                tasks_deleted = tasks_deleted.saturating_add(batch.tasks_deleted);
                shadow_comparisons_deleted =
                    shadow_comparisons_deleted.saturating_add(batch.shadow_comparisons_deleted);
                println!(
                    "cleanup_progress tasks_deleted={} shadow_deleted={}",
                    tasks_deleted, shadow_comparisons_deleted
                );
                if !batch.more_remaining {
                    break;
                }
            }
            drop(store);

            let quick_check = maintenance.integrity_check()?;
            println!("quick_check={quick_check}");
            let checkpoint = maintenance.checkpoint()?;
            println!(
                "checkpoint busy={} log_frames={} checkpointed_frames={}",
                checkpoint.busy_frames, checkpoint.log_frames, checkpoint.checkpointed_frames
            );
            if compact {
                maintenance.compact()?;
                println!("compact=completed");
            }
        }
        Command::DailyReport {
            config,
            paper_csv,
            slo_dir,
            pending_json,
            output,
        } => {
            let config = load_required_config(&config)?;
            let paper_csv = paper_csv
                .unwrap_or_else(|| PathBuf::from(&config.alert.alpha_paper_settlement_csv_path));
            let slo_dir = slo_dir.unwrap_or_else(|| PathBuf::from(&config.slo.artifacts_dir));
            let now = chrono::Utc::now();
            let output = output.unwrap_or_else(|| {
                daily_report::default_daily_report_output_path(
                    &PathBuf::from(&config.daily_report.artifacts_dir),
                    now,
                )
            });
            let outcomes = risk_report::load_paper_outcomes_from_csv(&paper_csv)?;
            let slo_summaries = ops_report::load_slo_summaries_from_dir(&slo_dir)?;
            let pending_summary = if let Some(pending_json) = pending_json {
                daily_report::PendingSettlementSummary::from_pending_file(
                    &pending_json,
                    now,
                    config.daily_report.pending_overdue_minutes,
                )?
            } else {
                let legacy_paths = known_legacy_pending_files(&config)
                    .into_iter()
                    .filter(|file| {
                        config.settlement.mode(file.lane)
                            != trading_system::config::SettlementLaneMode::Kernel
                    })
                    .map(|file| file.path)
                    .collect::<Vec<_>>();
                daily_report::PendingSettlementSummary::from_pending_files(
                    &legacy_paths,
                    now,
                    config.daily_report.pending_overdue_minutes,
                )?
            };
            let settlement_store = SqliteSettlementStore::open(
                &config.settlement.database_path,
                config.settlement.busy_timeout_ms,
            )?;
            let settlement_health = load_health(&settlement_store, now.timestamp_millis())?;
            let thresholds = GovernanceThresholds {
                min_samples: config.governance.min_paper_samples,
                min_win_rate: config.governance.min_win_rate,
                min_expectancy_r: config.governance.min_expectancy_r,
                max_losing_streak: config.governance.max_losing_streak,
                demote_after_failures: config.governance.demote_after_failures,
            };
            let report = daily_report::build_daily_report(daily_report::DailyReportInput {
                generated_at: now,
                outcomes,
                slo_summaries,
                thresholds,
                pending_summary,
                settlement_health,
                slo_latency_warn_ms: config.slo.latency_warn_ms,
                slo_availability_warn: config.slo.availability_warn,
            });
            daily_report::write_daily_report_json(&report, &output)?;
            println!("{}", daily_report::format_daily_report(&report));
            println!("日报已写入 {}", output.display());
            let daily_artifacts = PathBuf::from(&config.daily_report.artifacts_dir);
            let runtime_resets_dir = daily_artifacts
                .parent()
                .unwrap_or_else(|| Path::new("artifacts"))
                .join("runtime_resets");
            let run_id = format!("daily-{}-{}", now.timestamp_millis(), std::process::id());
            if let Some(archive) =
                archive_kernel_legacy_pending_files(&config, &runtime_resets_dir, &run_id)?
            {
                println!(
                    "旧 pending 已安全归档并验证：{}",
                    archive.archive_path.display()
                );
            }
        }
        Command::MicrostructureEdge {
            config,
            path,
            research_action,
            min_samples,
            cluster_gap_sec,
            top,
            recent_hours,
            window_hours,
            train_fraction,
            schedule_seed,
            slot_start_ms,
            random_offset_minutes,
            window_start_ms,
            window_end_ms,
            settlement_delay_sec,
            finalized_at_ms,
            include_low_quality,
            output_json,
        } => {
            let config = load_required_config(&config)?;
            let path = path
                .unwrap_or_else(|| PathBuf::from(&config.alert.microstructure_markouts_csv_path));
            let (mut records, window_coverage) = match (window_start_ms, window_end_ms) {
                (Some(start_ms), Some(end_ms)) => {
                    let loaded = microstructure_edge::load_microstructure_markout_window(
                        &path, start_ms, end_ms,
                    )?;
                    (loaded.records, Some(loaded.coverage))
                }
                _ => (
                    microstructure_edge::load_microstructure_markouts_csv(&path)?,
                    None,
                ),
            };
            if let Some(recent_hours) = recent_hours {
                records = microstructure_edge::filter_recent_records(&records, recent_hours);
            }
            if let Some(research_action) = research_action {
                records.retain(|record| record.research_action == research_action);
            }
            let edge_config = microstructure_edge::EdgeBaselineConfig {
                min_samples,
                cluster_gap_sec,
                high_confidence_only: !include_low_quality,
                execution_grade_only: !include_low_quality,
                max_markout_lag_ms: config.microstructure_samples.max_markout_lag_ms,
            };
            let forward_values = (
                schedule_seed,
                slot_start_ms,
                random_offset_minutes,
                window_start_ms,
                window_end_ms,
                finalized_at_ms,
            );
            let forward_spec = match forward_values {
                (
                    Some(schedule_seed),
                    Some(slot_start_ms),
                    Some(random_offset_minutes),
                    Some(window_start_ms),
                    Some(window_end_ms),
                    Some(finalized_at_ms),
                ) => {
                    anyhow::ensure!(
                        recent_hours.is_none() && window_hours.is_none(),
                        "forward window options cannot be combined with historical window options"
                    );
                    Some(microstructure_edge::ForwardWindowSpec {
                        schedule_seed,
                        slot_start_ms,
                        random_offset_minutes,
                        window_start_ms,
                        window_end_ms,
                        settlement_delay_sec,
                        finalized_at_ms,
                    })
                }
                (None, None, None, None, None, None) => None,
                _ => anyhow::bail!(
                    "forward window requires schedule-seed, slot-start-ms, random-offset-minutes, window-start-ms, window-end-ms, and finalized-at-ms"
                ),
            };
            anyhow::ensure!(
                train_fraction.is_none() || (forward_spec.is_none() && window_hours.is_none()),
                "train-fraction cannot be combined with forward or fixed-window options"
            );
            let output_payload = if let Some(train_fraction) = train_fraction {
                let report = microstructure_edge::build_out_of_sample_edge_report(
                    &records,
                    edge_config,
                    train_fraction,
                )?;
                println!(
                    "时间顺序样本外验证 | train={:.1}% | train_groups={} | train_eval={} | oos_eval={}",
                    train_fraction * 100.0,
                    report.selected_train_groups,
                    report.train.evaluated_rows,
                    report.evaluation.evaluated_rows
                );
                println!(
                    "训练段:\n{}验证段:\n{}",
                    microstructure_edge::format_edge_baseline_report(&report.train, top),
                    microstructure_edge::format_edge_baseline_report(&report.evaluation, top)
                );
                serde_json::to_string_pretty(&report)?
            } else if let Some(spec) = forward_spec {
                let mut report = microstructure_edge::build_forward_window_edge_report(
                    &records,
                    edge_config,
                    spec,
                )?;
                report.coverage = window_coverage;
                println!(
                    "实时随机窗口 | slot={} | offset={}m | window={} -> {} | settle={}s",
                    report.schedule.slot_start,
                    report.schedule.random_offset_minutes,
                    report.schedule.window_start,
                    report.schedule.window_end,
                    report.schedule.settlement_delay_sec
                );
                println!(
                    "{}",
                    microstructure_edge::format_edge_baseline_report(&report.report, top)
                );
                serde_json::to_string_pretty(&report)?
            } else if let Some(window_hours) = window_hours {
                let reports = microstructure_edge::build_windowed_edge_baseline_reports(
                    &records,
                    edge_config,
                    window_hours,
                );
                println!(
                    "{}",
                    microstructure_edge::format_windowed_edge_baseline_reports(&reports, top)
                );
                serde_json::to_string_pretty(&reports)?
            } else {
                let report = microstructure_edge::build_edge_baseline_report(&records, edge_config);
                println!(
                    "{}",
                    microstructure_edge::format_edge_baseline_report(&report, top)
                );
                serde_json::to_string_pretty(&report)?
            };
            let output_json = output_json.unwrap_or_else(|| {
                let template = if window_start_ms.is_some() {
                    &config.research_outputs.forward_edge_report_template
                } else {
                    &config.research_outputs.microstructure_edge_report_template
                };
                render_research_output_path(template, window_start_ms, window_end_ms)
            });
            if let Some(parent) = output_json.parent() {
                if !parent.as_os_str().is_empty() {
                    std::fs::create_dir_all(parent).with_context(|| {
                        format!("failed to create output dir {}", parent.display())
                    })?;
                }
            }
            std::fs::write(&output_json, output_payload)
                .with_context(|| format!("failed to write {}", output_json.display()))?;
            eprintln!("edge 报表 JSON 已写入 {}", output_json.display());
        }
        Command::MicrostructureAsofReversal {
            config,
            path,
            horizons_sec,
            min_samples,
            min_baseline_samples,
            cluster_gap_sec,
            history_hours,
            window_start_ms,
            window_end_ms,
            max_markout_lag_ms,
            include_low_quality,
            output_json,
        } => {
            let config = load_required_config(&config)?;
            anyhow::ensure!(
                window_start_ms.is_some() == window_end_ms.is_some(),
                "as-of reversal window requires both window-start-ms and window-end-ms"
            );
            let path = path
                .unwrap_or_else(|| PathBuf::from(&config.alert.microstructure_markouts_csv_path));
            let records = if let (Some(start_ms), Some(end_ms)) = (window_start_ms, window_end_ms) {
                let history_start_ms = start_ms.saturating_sub(history_hours as i64 * 3_600_000);
                microstructure_edge::load_microstructure_markout_window(
                    &path,
                    history_start_ms,
                    end_ms,
                )?
                .records
            } else {
                microstructure_edge::load_microstructure_markouts_csv(&path)?
            };
            let report = microstructure_asof_reversal::build_asof_reversal_report(
                &records,
                microstructure_asof_reversal::AsOfReversalConfig {
                    horizons_sec: parse_horizons(&horizons_sec)?,
                    min_samples,
                    min_baseline_samples,
                    cluster_gap_sec,
                    high_confidence_only: !include_low_quality,
                    execution_grade_only: !include_low_quality,
                    max_markout_lag_ms,
                    candidate_window_ms: window_start_ms.zip(window_end_ms),
                },
            );
            println!(
                "as-of 反转报告 | 输入={} | 历史有效={} | 当前窗口={} | 组合={}",
                report.input_rows,
                report.eligible_rows,
                report.clustered_rows,
                report.groups.len()
            );
            let output_json = output_json.unwrap_or_else(|| {
                let template = if window_start_ms.is_some() {
                    &config
                        .research_outputs
                        .forward_asof_reversal_report_template
                } else {
                    &config
                        .research_outputs
                        .microstructure_asof_reversal_report_template
                };
                render_research_output_path(template, window_start_ms, window_end_ms)
            });
            if let Some(parent) = output_json.parent() {
                if !parent.as_os_str().is_empty() {
                    std::fs::create_dir_all(parent).with_context(|| {
                        format!("failed to create output dir {}", parent.display())
                    })?;
                }
            }
            std::fs::write(&output_json, serde_json::to_string_pretty(&report)?)
                .with_context(|| format!("failed to write {}", output_json.display()))?;
            eprintln!("as-of 反转报告 JSON 已写入 {}", output_json.display());
        }
        Command::MicrostructureFreezeUpdate {
            config,
            path,
            window_id,
            window_start_ms,
            window_end_ms,
            settlement_delay_sec,
            finalized_at_ms,
            cluster_gap_sec,
            include_low_quality,
            state_path,
            output_json,
        } => {
            let config = load_required_config(&config)?;
            anyhow::ensure!(
                config.microstructure_freeze.enabled,
                "microstructure freeze pipeline is disabled"
            );
            anyhow::ensure!(
                !config.microstructure_freeze.auto_register_paper
                    && !config.microstructure_freeze.auto_register_live,
                "automatic Paper or Live registration is forbidden"
            );
            anyhow::ensure!(
                window_end_ms > window_start_ms,
                "freeze window end must be after start"
            );
            let settlement_delay_ms = i64::try_from(settlement_delay_sec)
                .context("settlement delay exceeds i64")?
                .saturating_mul(1_000);
            anyhow::ensure!(
                finalized_at_ms >= window_end_ms.saturating_add(settlement_delay_ms),
                "freeze window cannot finalize before all 600s markouts are due"
            );

            let path = path
                .unwrap_or_else(|| PathBuf::from(&config.alert.microstructure_markouts_csv_path));
            let loaded = microstructure_edge::load_microstructure_markout_window(
                &path,
                window_start_ms,
                window_end_ms,
            )?;
            loaded.ensure_complete()?;
            let edge_config = microstructure_edge::EdgeBaselineConfig {
                min_samples: 1,
                cluster_gap_sec,
                high_confidence_only: !include_low_quality,
                execution_grade_only: !include_low_quality,
                max_markout_lag_ms: config.microstructure_samples.max_markout_lag_ms,
            };
            let metrics = microstructure_edge::build_freeze_window_metrics(
                &loaded.records,
                edge_config,
                window_start_ms,
                window_end_ms,
            );
            let window = microstructure_freeze::FreezeWindowUpdate {
                window_id,
                window_start_ms,
                window_end_ms,
                finalized_at_ms,
                metrics,
            };
            let state_path = state_path
                .unwrap_or_else(|| PathBuf::from(&config.microstructure_freeze.state_path));
            let _state_lock = microstructure_freeze::acquire_freeze_state_lock(&state_path)?;
            let mut state = microstructure_freeze::load_freeze_state(&state_path)?;
            let update = microstructure_freeze::apply_freeze_window(
                &mut state,
                &config.microstructure_freeze,
                &window,
            )?;
            microstructure_freeze::persist_freeze_state_atomic(&state_path, &state)?;

            let output_json = output_json.unwrap_or_else(|| {
                render_research_output_path(
                    &config.microstructure_freeze.report_template,
                    Some(window_start_ms),
                    Some(window_end_ms),
                )
            });
            let report = microstructure_freeze::FrozenValidationReport {
                schema_version: microstructure_freeze::FREEZE_STATE_SCHEMA_VERSION.to_string(),
                generated_at_ms: finalized_at_ms,
                window,
                update: update.clone(),
                state: microstructure_freeze::FrozenValidationStateSummary::from_state(&state),
            };
            microstructure_freeze::persist_frozen_validation_report_atomic(&output_json, &report)?;
            println!(
                "[冻结] window={} | duplicate={} | new={} | candidates={} | state={} | report={}",
                update.window_id,
                update.duplicate_window,
                update.newly_frozen.len(),
                update.candidate_count,
                state_path.display(),
                output_json.display()
            );
        }
        Command::ThreeStateBacktest {
            config: config_path,
            state_path,
            markout_path,
            include_legacy,
            train_fraction,
            output_json,
        } => {
            let runtime_config = load_required_config(&config_path)?;
            let state_paths =
                three_state_backtest::discover_history_paths(&state_path, include_legacy);
            let markout_paths =
                three_state_backtest::discover_history_paths(&markout_path, include_legacy);
            let backtest_config = three_state_backtest::ThreeStateBacktestConfig { train_fraction };
            let report = three_state_backtest::build_three_state_backtest_from_paths(
                &state_paths,
                &markout_paths,
                backtest_config,
            )?;
            println!(
                "历史文件 | state={} | markout={}",
                state_paths
                    .iter()
                    .map(|path| path.display().to_string())
                    .collect::<Vec<_>>()
                    .join(", "),
                markout_paths
                    .iter()
                    .map(|path| path.display().to_string())
                    .collect::<Vec<_>>()
                    .join(", ")
            );
            println!(
                "{}",
                three_state_backtest::format_three_state_backtest_report(&report)
            );
            let output_json = output_json.unwrap_or_else(|| {
                render_research_output_path(
                    &runtime_config
                        .research_outputs
                        .three_state_backtest_report_template,
                    None,
                    None,
                )
            });
            let output_json = three_state_backtest::write_compressed_json(&report, &output_json)?;
            println!("三态历史回放 JSON.GZ 已写入 {}", output_json.display());
        }
        Command::AlphaContextEdge {
            config,
            path,
            cluster_gap_sec,
            min_samples,
            top,
            recent_hours,
            window_start_ms,
            window_end_ms,
            generation_id,
            finalized_at_ms,
            selected_only,
            execution_allowed_only,
            skip_empty_output,
            output_json,
        } => {
            let config = load_required_config(&config)?;
            let path = path
                .unwrap_or_else(|| PathBuf::from(&config.alert.alpha_context_markouts_csv_path));
            let mut records = alpha_context::load_alpha_context_markouts_csv(&path)?;
            anyhow::ensure!(
                recent_hours.is_none() || (window_start_ms.is_none() && window_end_ms.is_none()),
                "--recent-hours cannot be combined with an exact Alpha window"
            );
            if let Some(recent_hours) = recent_hours {
                records =
                    alpha_context::filter_recent_alpha_context_records(&records, recent_hours);
            }
            let window = match (window_start_ms, window_end_ms) {
                (Some(window_start_ms), Some(window_end_ms)) => {
                    let generation_id = generation_id
                        .filter(|value| !value.trim().is_empty())
                        .context("--generation-id is required for an exact Alpha window")?;
                    let finalized_at_ms = finalized_at_ms
                        .context("--finalized-at-ms is required for an exact Alpha window")?;
                    anyhow::ensure!(
                        finalized_at_ms >= window_end_ms,
                        "Alpha window cannot be finalized before its end"
                    );
                    records = alpha_context::filter_alpha_context_records_by_window(
                        &records,
                        window_start_ms,
                        window_end_ms,
                    )?;
                    Some(alpha_context::AlphaContextWindowFinalization {
                        generation_id,
                        window_start_ms,
                        window_end_ms,
                        finalized_at_ms,
                    })
                }
                (None, None) => {
                    anyhow::ensure!(
                        generation_id.is_none() && finalized_at_ms.is_none(),
                        "Alpha window provenance requires --window-start-ms and --window-end-ms"
                    );
                    None
                }
                _ => {
                    anyhow::bail!("--window-start-ms and --window-end-ms must be provided together")
                }
            };
            let mut report = alpha_context::build_alpha_context_edge_report(
                &records,
                alpha_context::AlphaContextEdgeConfig {
                    min_samples,
                    selected_only,
                    execution_allowed_only,
                    cluster_gap_sec,
                    max_markout_lag_ms: config.microstructure_samples.max_markout_lag_ms,
                },
            );
            report.window = window;
            println!(
                "{}",
                alpha_context::format_alpha_context_edge_report(&report, top)
            );
            if !alpha_context::alpha_context_edge_output_required(&report, skip_empty_output) {
                eprintln!(
                    "Alpha上下文窗口无合格 Edge；未写入 Edge JSON | input={} evaluated={}",
                    report.input_rows, report.evaluated_rows
                );
            } else {
                let output_json = output_json.unwrap_or_else(|| {
                    render_research_output_path(
                        &config.research_outputs.alpha_context_edge_report_template,
                        None,
                        None,
                    )
                });
                if let Some(parent) = output_json.parent() {
                    if !parent.as_os_str().is_empty() {
                        std::fs::create_dir_all(parent).with_context(|| {
                            format!("failed to create output dir {}", parent.display())
                        })?;
                    }
                }
                std::fs::write(&output_json, serde_json::to_vec_pretty(&report)?)
                    .with_context(|| format!("failed to write {}", output_json.display()))?;
                eprintln!("Alpha上下文 Edge JSON 已写入 {}", output_json.display());
            }
        }
    }
    Ok(())
}

fn start_fresh_research(root: &Path, config_path: &Path) -> anyhow::Result<()> {
    let root = std::fs::canonicalize(root)
        .with_context(|| format!("failed to resolve repository root {}", root.display()))?;
    let launcher = root.join("scripts/start_all_research.sh");
    anyhow::ensure!(
        launcher.is_file(),
        "fresh research launcher does not exist: {}",
        launcher.display()
    );
    println!("归档验证完成，正在启动新一轮研究：{}", launcher.display());
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        let error = std::process::Command::new("bash")
            .arg(&launcher)
            .arg("--config")
            .arg(config_path)
            .current_dir(&root)
            .exec();
        Err(error).with_context(|| format!("failed to execute {}", launcher.display()))
    }
    #[cfg(not(unix))]
    {
        let status = std::process::Command::new("bash")
            .arg(&launcher)
            .arg("--config")
            .arg(config_path)
            .current_dir(&root)
            .status()
            .with_context(|| format!("failed to execute {}", launcher.display()))?;
        anyhow::ensure!(status.success(), "fresh research launcher failed");
        Ok(())
    }
}

pub(super) fn validate_liquidity_output_mode(
    watch: bool,
    output: LiquidityOutputMode,
) -> anyhow::Result<()> {
    if watch && output == LiquidityOutputMode::Json {
        anyhow::bail!("`liquidity --watch` 不能搭配 `--output json`，请使用 `--output json-stream`")
    }
    if !watch && output == LiquidityOutputMode::JsonStream {
        anyhow::bail!("`--output json-stream` 只能与 `--watch` 一起使用")
    }
    if !watch && output == LiquidityOutputMode::LatencyJsonStream {
        anyhow::bail!("`--output latency-json-stream` 只能与 `--watch` 一起使用")
    }
    Ok(())
}

pub(super) fn research_paths_refer_same_location(
    left: &Path,
    right: &Path,
) -> anyhow::Result<bool> {
    Ok(normalize_research_path(left)? == normalize_research_path(right)?)
}

fn normalize_research_path(path: &Path) -> anyhow::Result<PathBuf> {
    let absolute = if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir()?.join(path)
    };
    let mut lexical = PathBuf::new();
    for component in absolute.components() {
        match component {
            Component::Prefix(prefix) => lexical.push(prefix.as_os_str()),
            Component::RootDir => lexical.push(component.as_os_str()),
            Component::CurDir => {}
            Component::ParentDir => {
                lexical.pop();
            }
            Component::Normal(part) => lexical.push(part),
        }
    }

    let mut existing = lexical.as_path();
    let mut missing = Vec::<OsString>::new();
    while !existing.exists() {
        let name = existing
            .file_name()
            .with_context(|| format!("cannot resolve research path {}", path.display()))?;
        missing.push(name.to_os_string());
        existing = existing
            .parent()
            .with_context(|| format!("cannot resolve research path {}", path.display()))?;
    }
    let mut normalized = std::fs::canonicalize(existing)
        .with_context(|| format!("failed to resolve research path {}", path.display()))?;
    for component in missing.into_iter().rev() {
        normalized.push(component);
    }
    Ok(normalized)
}

fn render_research_output_path(
    template: &str,
    window_start_ms: Option<i64>,
    window_end_ms: Option<i64>,
) -> PathBuf {
    let timestamp = chrono::Utc::now().format("%Y%m%dT%H%M%SZ").to_string();
    let window_start = window_start_ms
        .map(|value| (value / 1_000).to_string())
        .unwrap_or_else(|| "window_start".to_string());
    let window_end = window_end_ms
        .map(|value| (value / 1_000).to_string())
        .unwrap_or_else(|| "window_end".to_string());
    PathBuf::from(
        template
            .replace("{timestamp}", &timestamp)
            .replace("{window_start}", &window_start)
            .replace("{window_end}", &window_end),
    )
}

fn parse_sample_phase(value: &str) -> Option<SamplePhase> {
    match value {
        "M0" | "m0" => Some(SamplePhase::M0),
        "M3" | "m3" => Some(SamplePhase::M3),
        "M5" | "m5" => Some(SamplePhase::M5),
        "M8" | "m8" => Some(SamplePhase::M8),
        _ => None,
    }
}

fn expected_poly_two_leg_event_ids(
    window_start_ms: i64,
    window_end_ms: i64,
) -> anyhow::Result<BTreeSet<String>> {
    const EVENT_MS: i64 = 600_000;
    anyhow::ensure!(
        window_end_ms - window_start_ms == 7_200_000,
        "cross-market fusion window must be exactly two hours"
    );
    anyhow::ensure!(
        window_start_ms.rem_euclid(EVENT_MS) == 0 && window_end_ms.rem_euclid(EVENT_MS) == 0,
        "cross-market fusion window must align to the ten-minute event grid"
    );
    Ok((window_start_ms..window_end_ms)
        .step_by(EVENT_MS as usize)
        .map(|event_start_ms| format!("poly-two-leg-event-v1-{event_start_ms}"))
        .collect())
}

fn complete_timed_poly_event_ids(
    rows: &[poly_two_leg_report::PolyTwoLegReportRow],
    expected_event_ids: &BTreeSet<String>,
) -> BTreeSet<String> {
    let expected_phases = BTreeSet::from([
        SamplePhase::M0,
        SamplePhase::M3,
        SamplePhase::M5,
        SamplePhase::M8,
    ]);
    expected_event_ids
        .iter()
        .filter(|event_id| {
            let phases = rows
                .iter()
                .filter(|row| row.timely && &row.event_cluster_id == *event_id)
                .filter_map(|row| parse_sample_phase(&row.sample_phase))
                .collect::<BTreeSet<_>>();
            phases == expected_phases
        })
        .cloned()
        .collect()
}

fn single_channel_version(
    rows: &[poly_two_leg_report::PolyTwoLegReportRow],
    value: impl Fn(&poly_two_leg_report::PolyTwoLegReportRow) -> &str,
) -> String {
    let versions = rows
        .iter()
        .map(value)
        .filter(|version| !version.is_empty())
        .collect::<BTreeSet<_>>();
    match versions.len() {
        0 => "unavailable".to_string(),
        1 => versions
            .into_iter()
            .next()
            .unwrap_or("unavailable")
            .to_string(),
        _ => format!(
            "mixed:{}",
            versions.into_iter().collect::<Vec<_>>().join("+")
        ),
    }
}

fn channel_versions_are_mixed(rows: &[poly_two_leg_report::PolyTwoLegReportRow]) -> bool {
    [
        single_channel_version(rows, |row| &row.markov_model_version),
        single_channel_version(rows, |row| &row.binance_model_version),
        single_channel_version(rows, |row| &row.fusion_model_version),
    ]
    .iter()
    .any(|version| version.starts_with("mixed:"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use trading_system::research::poly_two_leg_report::PolyTwoLegReportRow;

    #[test]
    fn v5_comparison_loader_rejects_ambiguous_event_labels() {
        let path = std::env::temp_dir().join(format!(
            "joint-path-v5-invalid-bool-{}-{}.csv",
            std::process::id(),
            chrono::Utc::now().timestamp_nanos_opt().unwrap_or_default()
        ));
        fs::write(
            &path,
            "signal_ts_ms,target_ts_ms,timely,final_p_up,event_up\n1000,601000,true,0.6,maybe\n",
        )
        .unwrap();

        let error = load_v5_comparison_samples(&path).unwrap_err();

        fs::remove_file(path).unwrap();
        assert!(error.to_string().contains("event_up"));
    }

    #[test]
    fn v5_comparison_loader_accepts_settlement_direction_and_skips_flat_rows() {
        let path = std::env::temp_dir().join(format!(
            "joint-path-v5-settlement-{}-{}.csv",
            std::process::id(),
            chrono::Utc::now().timestamp_nanos_opt().unwrap_or_default()
        ));
        fs::write(
            &path,
            "signal_ts_ms,target_ts_ms,timely,p_up,event_direction\n1000,601000,true,0.6,up\n2000,602000,true,0.5,flat\n3000,603000,false,0.4,down\n4000,604000,true,0.3,down\n",
        )
        .unwrap();

        let samples = load_v5_comparison_samples(&path).unwrap();

        fs::remove_file(path).unwrap();
        assert_eq!(samples.len(), 2);
        assert!(samples[0].event_up);
        assert!(!samples[1].event_up);
    }

    #[test]
    fn complete_timed_poly_event_ids_skips_late_events() {
        let complete_event = "poly-two-leg-event-v1-complete";
        let late_event = "poly-two-leg-event-v1-late";
        let mut rows = Vec::new();
        for phase in ["M0", "M3", "M5", "M8"] {
            rows.push(PolyTwoLegReportRow::from_complete_event(
                complete_event,
                phase,
                1_000,
                true,
                0.5,
                0.5,
                0.5,
            ));
            let mut late = PolyTwoLegReportRow::from_complete_event(
                late_event, phase, 1_000, true, 0.5, 0.5, 0.5,
            );
            late.timely = false;
            rows.push(late);
        }
        let expected = BTreeSet::from([complete_event.to_string(), late_event.to_string()]);

        assert_eq!(
            complete_timed_poly_event_ids(&rows, &expected),
            BTreeSet::from([complete_event.to_string()])
        );
    }
}
