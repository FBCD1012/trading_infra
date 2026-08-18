use super::*;

pub(super) fn load_m3_v3_calibration_artifact(
    candidate_dir: &Path,
) -> anyhow::Result<M3V3CalibrationArtifact> {
    let path = candidate_dir.join(M3_V3_CANDIDATE_FILE);
    let bytes = fs::read(&path).with_context(|| format!("failed to read {}", path.display()))?;
    let artifact: M3V3CalibrationArtifact = serde_json::from_slice(&bytes)
        .with_context(|| format!("invalid M3 v3 artifact {}", path.display()))?;
    validate_m3_v3_calibration_artifact(&artifact)?;
    Ok(artifact)
}

pub(super) fn validate_future_requirements(
    requirements: &M3V3FutureRequirements,
) -> anyhow::Result<()> {
    ensure!(
        requirements.initial_checkpoint_events > 0
            && requirements.initial_checkpoint_events < requirements.min_events,
        "M3 v3 future checkpoint requirements are invalid"
    );
    ensure!(
        requirements.min_sessions > 0
            && requirements.min_volatility_regimes > 0
            && requirements.min_high_confidence_events > 0,
        "M3 v3 future coverage requirements are invalid"
    );
    ensure!(
        requirements.max_high_confidence_error_rate.is_finite()
            && (0.0..=1.0).contains(&requirements.max_high_confidence_error_rate)
            && (0.5..1.0).contains(&requirements.high_confidence_threshold),
        "M3 v3 future probability requirements are invalid"
    );
    ensure!(
        requirements.bootstrap_samples >= 20 && requirements.bootstrap_block_events > 0,
        "M3 v3 future bootstrap requirements are invalid"
    );
    ensure!(
        requirements.min_slice_events > 0
            && requirements.max_slice_brier_regression.is_finite()
            && requirements.max_slice_brier_regression >= 0.0,
        "M3 v3 future slice requirements are invalid"
    );
    Ok(())
}

pub(super) fn validate_future_identity(identity: &M3V3FutureIdentity) -> anyhow::Result<()> {
    ensure!(
        identity.schema_version == M3_V3_FUTURE_SCHEMA_VERSION,
        "unsupported M3 v3 future identity schema"
    );
    ensure!(
        !identity.actionable,
        "M3 v3 future identity must be non-actionable"
    );
    validate_future_requirements(&identity.requirements)?;
    validate_m3_v3_calibration_artifact(&identity.calibrator)?;
    ensure!(
        identity.source_identity_sha256 == identity.calibrator.source_identity_sha256
            && identity.source_model_version == identity.calibrator.source_model_version
            && identity.frozen_cutoff_ms == identity.calibrator.frozen_cutoff_ms,
        "M3 v3 future identity/calibrator mismatch"
    );
    ensure!(
        identity.identity_sha256 == future_identity_hash(identity)?,
        "M3 v3 future identity hash mismatch"
    );
    Ok(())
}

pub(super) fn future_identity_hash(identity: &M3V3FutureIdentity) -> anyhow::Result<String> {
    let mut unsigned = identity.clone();
    unsigned.identity_sha256.clear();
    let bytes = serde_json::to_vec(&unsigned)?;
    Ok(sha256_prefixed(&bytes))
}

pub fn build_m3_v3_future_report(state: &M3V3FutureState) -> anyhow::Result<M3V3FutureReport> {
    validate_future_identity(&state.identity)?;
    ensure!(
        !state.actionable,
        "M3 v3 future state must be non-actionable"
    );
    let mut session_counts = BTreeMap::new();
    let mut volatility_counts = BTreeMap::new();
    for event in &state.events {
        *session_counts.entry(event.session.clone()).or_insert(0) += 1;
        *volatility_counts
            .entry(event.volatility_regime.clone())
            .or_insert(0) += 1;
    }
    if state.events.is_empty() {
        return Ok(M3V3FutureReport {
            schema_version: M3_V3_FUTURE_SCHEMA_VERSION.to_string(),
            identity_sha256: state.identity.identity_sha256.clone(),
            generated_at_ms: Utc::now().timestamp_millis(),
            events: 0,
            raw_metrics: None,
            calibrated_metrics: None,
            brier_improvement: None,
            log_loss_improvement: None,
            brier_improvement_ci95: None,
            log_loss_improvement_ci95: None,
            session_counts,
            volatility_counts,
            initial_checkpoint_reached: false,
            readiness: M3V3FutureReadiness::WaitingFutureSamples,
            blockers: vec![format!(
                "future_events<{}",
                state.identity.requirements.min_events
            )],
            actionable: false,
        });
    }
    let (raw_metrics, calibrated_metrics) = {
        let raw = state
            .events
            .iter()
            .map(|event| {
                (
                    event.target_settlement_ms,
                    event.raw_up_probability,
                    event.actual_up,
                )
            })
            .collect::<Vec<_>>();
        let calibrated = state
            .events
            .iter()
            .map(|event| {
                (
                    event.target_settlement_ms,
                    event.calibrated_up_probability,
                    event.actual_up,
                )
            })
            .collect::<Vec<_>>();
        (
            m2_probability_metrics(&raw, state.identity.requirements.high_confidence_threshold)?,
            m2_probability_metrics(
                &calibrated,
                state.identity.requirements.high_confidence_threshold,
            )?,
        )
    };
    let brier_interval = paired_improvement_interval(
        &state.events,
        state.identity.requirements.bootstrap_samples,
        state.identity.requirements.bootstrap_block_events,
        7_341_991,
        PairedLoss::Brier,
    )?;
    let log_loss_interval = paired_improvement_interval(
        &state.events,
        state.identity.requirements.bootstrap_samples,
        state.identity.requirements.bootstrap_block_events,
        9_991_337,
        PairedLoss::LogLoss,
    )?;
    let max_session_brier_regression = max_slice_brier_regression(
        &state.events,
        |event| event.session.as_str(),
        state.identity.requirements.min_slice_events,
    );
    let max_volatility_brier_regression = max_slice_brier_regression(
        &state.events,
        |event| event.volatility_regime.as_str(),
        state.identity.requirements.min_slice_events,
    );
    let evidence = M3V3FutureGateEvidence {
        events: state.events.len(),
        raw_brier: raw_metrics.brier,
        calibrated_brier: calibrated_metrics.brier,
        raw_log_loss: raw_metrics.log_loss,
        calibrated_log_loss: calibrated_metrics.log_loss,
        raw_ece: raw_metrics.ece,
        calibrated_ece: calibrated_metrics.ece,
        brier_improvement_ci95: brier_interval,
        log_loss_improvement_ci95: log_loss_interval,
        calibration_intercept: calibrated_metrics.calibration_intercept,
        calibration_slope: calibrated_metrics.calibration_slope,
        high_confidence_events: calibrated_metrics.high_confidence_events,
        high_confidence_error_rate: calibrated_metrics.high_confidence_error_rate,
        sessions: session_counts.len(),
        volatility_regimes: volatility_counts.len(),
        max_session_brier_regression,
        max_volatility_brier_regression,
    };
    let blockers = m3_v3_future_release_blockers(&evidence, &state.identity.requirements);
    let initial_checkpoint_reached =
        state.events.len() >= state.identity.requirements.initial_checkpoint_events;
    let readiness = if state.events.len() < state.identity.requirements.initial_checkpoint_events {
        M3V3FutureReadiness::Accumulating
    } else if state.events.len() < state.identity.requirements.min_events {
        M3V3FutureReadiness::InitialCheckpoint
    } else if blockers.is_empty() {
        M3V3FutureReadiness::ResearchValidated
    } else {
        M3V3FutureReadiness::ResearchRejected
    };
    Ok(M3V3FutureReport {
        schema_version: M3_V3_FUTURE_SCHEMA_VERSION.to_string(),
        identity_sha256: state.identity.identity_sha256.clone(),
        generated_at_ms: Utc::now().timestamp_millis(),
        events: state.events.len(),
        brier_improvement: Some(raw_metrics.brier - calibrated_metrics.brier),
        log_loss_improvement: Some(raw_metrics.log_loss - calibrated_metrics.log_loss),
        raw_metrics: Some(raw_metrics),
        calibrated_metrics: Some(calibrated_metrics),
        brier_improvement_ci95: Some(M3V3FutureInterval {
            lower: brier_interval.0,
            upper: brier_interval.1,
        }),
        log_loss_improvement_ci95: Some(M3V3FutureInterval {
            lower: log_loss_interval.0,
            upper: log_loss_interval.1,
        }),
        session_counts,
        volatility_counts,
        initial_checkpoint_reached,
        readiness,
        blockers,
        actionable: false,
    })
}

pub fn m3_v3_future_release_blockers(
    evidence: &M3V3FutureGateEvidence,
    requirements: &M3V3FutureRequirements,
) -> Vec<String> {
    let mut blockers = Vec::new();
    if evidence.events < requirements.min_events {
        blockers.push(format!("future_events<{}", requirements.min_events));
    }
    if evidence.calibrated_brier >= evidence.raw_brier {
        blockers.push("brier_not_better_than_raw_m3_v2".to_string());
    }
    if evidence.calibrated_log_loss >= evidence.raw_log_loss {
        blockers.push("log_loss_not_better_than_raw_m3_v2".to_string());
    }
    if evidence.brier_improvement_ci95.0 <= 0.0 {
        blockers.push("brier_improvement_interval_crosses_zero".to_string());
    }
    if evidence.log_loss_improvement_ci95.0 <= 0.0 {
        blockers.push("log_loss_improvement_interval_crosses_zero".to_string());
    }
    if evidence.calibrated_ece > evidence.raw_ece {
        blockers.push("ece_worse_than_raw_m3_v2".to_string());
    }
    if evidence.calibration_intercept.abs() > 0.1 {
        blockers.push("calibration_intercept_out_of_range".to_string());
    }
    if !(0.8..=1.2).contains(&evidence.calibration_slope) {
        blockers.push("calibration_slope_out_of_range".to_string());
    }
    if evidence.high_confidence_events < requirements.min_high_confidence_events {
        blockers.push(format!(
            "high_confidence_events<{}",
            requirements.min_high_confidence_events
        ));
    }
    if evidence
        .high_confidence_error_rate
        .is_some_and(|rate| rate > requirements.max_high_confidence_error_rate)
    {
        blockers.push("high_confidence_error_rate_too_high".to_string());
    }
    if evidence.sessions < requirements.min_sessions {
        blockers.push(format!("session_coverage<{}", requirements.min_sessions));
    }
    if evidence.volatility_regimes < requirements.min_volatility_regimes {
        blockers.push(format!(
            "volatility_regime_coverage<{}",
            requirements.min_volatility_regimes
        ));
    }
    if evidence.max_session_brier_regression > requirements.max_slice_brier_regression {
        blockers.push("material_session_brier_regression".to_string());
    }
    if evidence.max_volatility_brier_regression > requirements.max_slice_brier_regression {
        blockers.push("material_volatility_brier_regression".to_string());
    }
    blockers
}

#[derive(Debug, Clone, Copy)]
enum PairedLoss {
    Brier,
    LogLoss,
}

fn paired_improvement_interval(
    events: &[M3V3FutureEvent],
    samples: usize,
    block_events: usize,
    seed: u64,
    loss: PairedLoss,
) -> anyhow::Result<(f64, f64)> {
    ensure!(
        !events.is_empty() && samples >= 20 && block_events > 0,
        "invalid M3 v3 paired bootstrap configuration"
    );
    let improvements = events
        .iter()
        .map(|event| {
            let actual = f64::from(event.actual_up);
            match loss {
                PairedLoss::Brier => {
                    (event.raw_up_probability - actual).powi(2)
                        - (event.calibrated_up_probability - actual).powi(2)
                }
                PairedLoss::LogLoss => {
                    binary_log_loss(event.raw_up_probability, event.actual_up)
                        - binary_log_loss(event.calibrated_up_probability, event.actual_up)
                }
            }
        })
        .collect::<Vec<_>>();
    let blocks = improvements.chunks(block_events).collect::<Vec<_>>();
    let mut state = seed;
    let mut means = Vec::with_capacity(samples);
    for _ in 0..samples {
        let mut sum = 0.0;
        let mut count = 0;
        while count < improvements.len() {
            let block = blocks[m3_v3_next_index(&mut state, blocks.len())];
            for value in block {
                if count == improvements.len() {
                    break;
                }
                sum += value;
                count += 1;
            }
        }
        means.push(sum / count as f64);
    }
    means.sort_by(f64::total_cmp);
    Ok((m3_v3_quantile(&means, 0.025), m3_v3_quantile(&means, 0.975)))
}

fn max_slice_brier_regression<'a>(
    events: &'a [M3V3FutureEvent],
    key: impl Fn(&'a M3V3FutureEvent) -> &'a str,
    min_slice_events: usize,
) -> f64 {
    let mut slices = BTreeMap::<&str, Vec<&M3V3FutureEvent>>::new();
    for event in events {
        slices.entry(key(event)).or_default().push(event);
    }
    slices
        .values()
        .filter(|slice| slice.len() >= min_slice_events)
        .map(|slice| {
            slice
                .iter()
                .map(|event| {
                    let actual = f64::from(event.actual_up);
                    (event.calibrated_up_probability - actual).powi(2)
                        - (event.raw_up_probability - actual).powi(2)
                })
                .sum::<f64>()
                / slice.len() as f64
        })
        .fold(0.0_f64, f64::max)
}

fn binary_log_loss(probability: f64, actual_up: bool) -> f64 {
    let probability = probability.clamp(1e-9, 1.0 - 1e-9);
    if actual_up {
        -probability.ln()
    } else {
        -(1.0 - probability).ln()
    }
}

fn m3_v3_next_index(state: &mut u64, upper: usize) -> usize {
    *state ^= *state << 13;
    *state ^= *state >> 7;
    *state ^= *state << 17;
    (*state as usize) % upper
}

fn m3_v3_quantile(values: &[f64], probability: f64) -> f64 {
    let index = ((values.len() - 1) as f64 * probability).round() as usize;
    values[index]
}

pub(super) fn append_future_events(
    output_dir: &Path,
    events: &[M3V3FutureEvent],
) -> anyhow::Result<()> {
    if events.is_empty() {
        return Ok(());
    }
    let path = output_dir.join(M3_V3_FUTURE_EVENTS_FILE);
    let file = OpenOptions::new()
        .append(true)
        .open(&path)
        .with_context(|| format!("failed to append {}", path.display()))?;
    let mut writer = BufWriter::new(file);
    for event in events {
        writeln!(
            writer,
            "{},{},{},{},{:.12},{:.12},{},{},{},{}",
            event.event_cluster_id,
            event.model_version,
            event.observation_time_ms,
            event.target_settlement_ms,
            event.raw_up_probability,
            event.calibrated_up_probability,
            event.actual_up,
            event.session,
            event.volatility_regime,
            event.actionable,
        )?;
    }
    writer.flush()?;
    writer.get_ref().sync_all()?;
    Ok(())
}

pub(super) fn persist_future_state_and_report(
    output_dir: &Path,
    state: &M3V3FutureState,
    report: &M3V3FutureReport,
) -> anyhow::Result<()> {
    crate::storage::atomic_json::write_pretty_durable(
        &output_dir.join(M3_V3_FUTURE_STATE_FILE),
        state,
    )?;
    crate::storage::atomic_json::write_pretty_durable(
        &output_dir.join(M3_V3_FUTURE_REPORT_FILE),
        report,
    )
}

pub(super) struct M3V3UpdateLock {
    path: PathBuf,
}

impl M3V3UpdateLock {
    pub(super) fn acquire(path: &Path) -> anyhow::Result<Self> {
        OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(path)
            .with_context(|| {
                format!("M3 v3 future update is already running: {}", path.display())
            })?;
        Ok(Self {
            path: path.to_path_buf(),
        })
    }
}

impl Drop for M3V3UpdateLock {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
    }
}
