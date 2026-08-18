use super::*;
use sha2::{Digest, Sha256};
use std::{
    fs::File,
    io::{BufRead, BufReader},
    time::Instant,
};

pub(super) fn build(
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

pub(super) fn validate(path: &Path) -> anyhow::Result<()> {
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

pub(super) fn load_v5_comparison_samples(path: &Path) -> anyhow::Result<Vec<V5ComparisonSampleV1>> {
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
    trading_infra::storage::atomic_json::write_pretty_durable(path, value)
}
