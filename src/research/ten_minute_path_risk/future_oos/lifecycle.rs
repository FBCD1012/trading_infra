use super::*;

pub fn initialize_path_risk_future_oos(
    output_dir: &Path,
    artifact_path: &Path,
    samples_path: &Path,
    markouts_path: &Path,
    microstructure_path: &Path,
    config: &PathRiskFutureConfig,
) -> anyhow::Result<PathRiskFutureUpdateResult> {
    ensure!(
        artifact_path.is_file(),
        "PathRisk frozen artifact is missing"
    );
    ensure!(
        samples_path.is_file(),
        "PathRisk live sample source is missing"
    );
    ensure!(
        markouts_path.is_file(),
        "PathRisk markout source is missing"
    );
    ensure!(
        microstructure_path.is_file(),
        "PathRisk microstructure source is missing"
    );
    ensure!(
        config.observation_grace_ms >= 0,
        "PathRisk observation grace is invalid"
    );
    let artifact = load_path_risk_artifact(artifact_path)?;
    validate_path_risk_model(&artifact.model)?;
    let artifact_bytes = fs::read(artifact_path)?;
    let artifact_sha256 = sha256_hex(&artifact_bytes);
    let mut identity = PathRiskRuntimeIdentity {
        schema_version: PATH_RISK_RUNTIME_SCHEMA_VERSION.into(),
        identity_sha256: String::new(),
        artifact_sha256,
        artifact_id: artifact.artifact_id.clone(),
        model_version: artifact.model.model_version.clone(),
        frozen_cutoff_ms: artifact.model.training_cutoff_ms,
        samples_path: samples_path.to_path_buf(),
        markouts_path: markouts_path.to_path_buf(),
        microstructure_path: microstructure_path.to_path_buf(),
        config: config.clone(),
        created_at_ms: Utc::now().timestamp_millis(),
        structural_candidate_id: None,
        structural_kind: None,
        structural_recipe: None,
        oos_start_window_ms: None,
        actionable: false,
    };
    identity.identity_sha256 = identity_hash(&identity)?;
    ensure!(
        !output_dir.join(PATH_RISK_IDENTITY_FILE).exists(),
        "PathRisk future OOS is already initialized"
    );
    fs::create_dir_all(output_dir)
        .with_context(|| format!("failed to create {}", output_dir.display()))?;
    write_bytes_atomic(
        &output_dir.join(PATH_RISK_FROZEN_ARTIFACT_FILE),
        &artifact_bytes,
        false,
    )?;
    write_json_atomic(&output_dir.join(PATH_RISK_IDENTITY_FILE), &identity, false)?;
    initialize_csv(
        &output_dir.join(PATH_RISK_PREDICTIONS_FILE),
        PREDICTION_HEADER,
    )?;
    initialize_csv(
        &output_dir.join(PATH_RISK_SETTLEMENTS_FILE),
        SETTLEMENT_HEADER,
    )?;
    initialize_csv(
        &output_dir.join(PATH_RISK_COVERAGE_SETTLEMENTS_FILE),
        COVERAGE_SETTLEMENT_HEADER,
    )?;
    let state = PathRiskRuntimeState {
        schema_version: PATH_RISK_RUNTIME_SCHEMA_VERSION.into(),
        identity_sha256: identity.identity_sha256.clone(),
        updated_at_ms: identity.created_at_ms,
        events: Vec::new(),
        actionable: false,
    };
    let report = build_path_risk_oos_report(&state);
    write_json_atomic(
        &output_dir.join(PATH_RISK_RUNTIME_STATE_FILE),
        &state,
        false,
    )?;
    write_json_atomic(&output_dir.join(PATH_RISK_OOS_REPORT_FILE), &report, false)?;
    Ok(PathRiskFutureUpdateResult {
        state,
        report,
        added_predictions: 0,
        added_settlements: 0,
    })
}

pub fn initialize_path_risk_structural_future_oos(
    output_dir: &Path,
    candidate_path: &Path,
    samples_path: &Path,
    markouts_path: &Path,
    microstructure_path: &Path,
    config: &PathRiskFutureConfig,
) -> anyhow::Result<PathRiskFutureUpdateResult> {
    initialize_path_risk_structural_future_oos_at(
        output_dir,
        candidate_path,
        samples_path,
        markouts_path,
        microstructure_path,
        config,
        Utc::now().timestamp_millis(),
    )
}

pub fn initialize_path_risk_structural_future_oos_at(
    output_dir: &Path,
    candidate_path: &Path,
    samples_path: &Path,
    markouts_path: &Path,
    microstructure_path: &Path,
    config: &PathRiskFutureConfig,
    now_ms: i64,
) -> anyhow::Result<PathRiskFutureUpdateResult> {
    ensure!(now_ms > 0, "Path-Shape OOS initialization time is invalid");
    ensure!(candidate_path.is_file(), "Path-Shape candidate is missing");
    ensure!(
        samples_path.is_file(),
        "PathRisk live sample source is missing"
    );
    ensure!(
        markouts_path.is_file(),
        "PathRisk markout source is missing"
    );
    ensure!(
        microstructure_path.is_file(),
        "PathRisk microstructure source is missing"
    );
    ensure!(
        config.observation_grace_ms >= 0,
        "PathRisk observation grace is invalid"
    );
    let candidate = load_path_risk_structural_candidate(candidate_path)?;
    ensure!(
        candidate.kind == PathRiskVariantKind::Shape
            && candidate.recipe.kind == PathRiskVariantKind::Shape,
        "Path-Shape OOS requires a Shape candidate"
    );
    ensure!(
        candidate.blockers.is_empty()
            && candidate.model.blockers.is_empty()
            && candidate.model.state == PathRiskModelState::CollectingOos
            && !candidate.actionable
            && !candidate.model.actionable,
        "Path-Shape candidate has not passed historical validation"
    );
    let artifact_bytes = fs::read(candidate_path)?;
    let oos_start_window_ms = now_ms
        .div_euclid(600_000)
        .checked_add(1)
        .and_then(|window| window.checked_mul(600_000))
        .context("Path-Shape OOS start boundary overflow")?;
    let mut identity = PathRiskRuntimeIdentity {
        schema_version: PATH_RISK_RUNTIME_SCHEMA_VERSION.into(),
        identity_sha256: String::new(),
        artifact_sha256: sha256_hex(&artifact_bytes),
        artifact_id: candidate.candidate_id.clone(),
        model_version: candidate.model.model_version.clone(),
        frozen_cutoff_ms: candidate.model.training_cutoff_ms,
        samples_path: samples_path.to_path_buf(),
        markouts_path: markouts_path.to_path_buf(),
        microstructure_path: microstructure_path.to_path_buf(),
        config: config.clone(),
        created_at_ms: now_ms,
        structural_candidate_id: Some(candidate.candidate_id),
        structural_kind: Some(candidate.kind),
        structural_recipe: Some(candidate.recipe),
        oos_start_window_ms: Some(oos_start_window_ms),
        actionable: false,
    };
    identity.identity_sha256 = identity_hash(&identity)?;
    ensure!(
        !output_dir.join(PATH_RISK_IDENTITY_FILE).exists(),
        "PathRisk future OOS is already initialized"
    );
    fs::create_dir_all(output_dir)
        .with_context(|| format!("failed to create {}", output_dir.display()))?;
    write_bytes_atomic(
        &output_dir.join(PATH_RISK_STRUCTURAL_FROZEN_ARTIFACT_FILE),
        &artifact_bytes,
        false,
    )?;
    write_json_atomic(&output_dir.join(PATH_RISK_IDENTITY_FILE), &identity, false)?;
    initialize_csv(
        &output_dir.join(PATH_RISK_PREDICTIONS_FILE),
        PREDICTION_HEADER,
    )?;
    initialize_csv(
        &output_dir.join(PATH_RISK_SETTLEMENTS_FILE),
        SETTLEMENT_HEADER,
    )?;
    initialize_csv(
        &output_dir.join(PATH_RISK_COVERAGE_SETTLEMENTS_FILE),
        COVERAGE_SETTLEMENT_HEADER,
    )?;
    let state = PathRiskRuntimeState {
        schema_version: PATH_RISK_RUNTIME_SCHEMA_VERSION.into(),
        identity_sha256: identity.identity_sha256.clone(),
        updated_at_ms: now_ms,
        events: Vec::new(),
        actionable: false,
    };
    let report = build_path_risk_oos_report(&state);
    write_json_atomic(
        &output_dir.join(PATH_RISK_RUNTIME_STATE_FILE),
        &state,
        false,
    )?;
    write_json_atomic(&output_dir.join(PATH_RISK_OOS_REPORT_FILE), &report, false)?;
    Ok(PathRiskFutureUpdateResult {
        state,
        report,
        added_predictions: 0,
        added_settlements: 0,
    })
}

pub fn update_path_risk_future_oos(
    output_dir: &Path,
) -> anyhow::Result<PathRiskFutureUpdateResult> {
    update_path_risk_future_oos_at(output_dir, Utc::now().timestamp_millis())
}

pub fn update_path_risk_future_oos_at(
    output_dir: &Path,
    now_ms: i64,
) -> anyhow::Result<PathRiskFutureUpdateResult> {
    ensure!(now_ms > 0, "PathRisk runtime update time is invalid");
    let _lock = RuntimeLock::acquire(&output_dir.join(PATH_RISK_RUNTIME_LOCK_FILE))?;
    let identity = load_path_risk_runtime_identity(output_dir)?;
    let inference = load_frozen_inference(output_dir, &identity)?;
    let model = inference.model();
    let mut state = load_path_risk_runtime_state(output_dir)?;
    ensure!(
        state.identity_sha256 == identity.identity_sha256,
        "PathRisk runtime identity mismatch"
    );

    if let Some(anchor) = load_latest_path_risk_anchor(&identity.samples_path, now_ms)?
        && anchor.window_start_ms > identity.frozen_cutoff_ms
        && identity
            .oos_start_window_ms
            .is_none_or(|start| anchor.window_start_ms >= start)
        && !state
            .events
            .iter()
            .any(|event| event.window_id == anchor.window_id)
    {
        state
            .events
            .push(initialize_path_risk_runtime_event(anchor, model)?);
    }

    let all_snapshots = load_snapshots(&identity.microstructure_path)?;
    let live_snapshots = all_snapshots
        .snapshots
        .into_iter()
        .map(|snapshot| PathRiskLiveSnapshot {
            observation_id: snapshot.observation_id,
            sample_time_ms: snapshot.sample_time_ms,
            price: snapshot.price,
            price_source: snapshot.price_source,
            high_confidence: snapshot.high_confidence,
            execution_grade: snapshot.execution_grade,
            feature_values: snapshot.feature_values,
        })
        .collect::<Vec<_>>();
    let mut added_predictions = 0;
    for event in &mut state.events {
        let relevant = live_snapshots
            .iter()
            .filter(|snapshot| {
                (event.window_start_ms..=event.target_settlement_ms)
                    .contains(&snapshot.sample_time_ms)
            })
            .cloned()
            .collect::<Vec<_>>();
        added_predictions += match &inference {
            FrozenPathRiskInference::Standard(artifact) => advance_path_risk_runtime_event(
                event,
                now_ms,
                &relevant,
                &artifact.model,
                identity.config.dataset.max_snapshot_age_ms,
                identity.config.observation_grace_ms,
            )?,
            FrozenPathRiskInference::Structural(candidate) => {
                advance_path_risk_structural_runtime_event(
                    event,
                    now_ms,
                    &relevant,
                    candidate,
                    identity.config.dataset.max_snapshot_age_ms,
                    identity.config.observation_grace_ms,
                )?
            }
        };
    }

    let needs_settlement = state.events.iter().any(|event| {
        now_ms >= event.target_settlement_ms
            && event.phases.values().any(|phase| {
                phase.prediction.is_some()
                    && phase.settlement.is_none()
                    && phase.lifecycle != PathRiskLiveLifecycle::NotEvaluable
            })
    });
    let mut added_settlements = 0;
    if needs_settlement {
        let dataset = build_path_risk_dataset(
            &identity.markouts_path,
            &identity.microstructure_path,
            &identity.config.dataset,
        )?;
        for event in &mut state.events {
            if now_ms >= event.target_settlement_ms {
                added_settlements += settle_path_risk_runtime_event(event, &dataset.rows)?;
                if now_ms > event.target_settlement_ms + identity.config.dataset.max_markout_lag_ms
                {
                    for phase in event.phases.values_mut() {
                        if phase.prediction.is_some()
                            && phase.settlement.is_none()
                            && phase.lifecycle != PathRiskLiveLifecycle::NotEvaluable
                        {
                            phase.lifecycle = PathRiskLiveLifecycle::NotEvaluable;
                            phase.reason = Some("path_settlement_not_evaluable".into());
                        }
                    }
                }
            }
        }
    }
    state.events.sort_by_key(|event| event.window_start_ms);
    state.updated_at_ms = now_ms;
    append_prediction_rows(output_dir, &state.events)?;
    append_settlement_rows(output_dir, &state.events)?;
    append_coverage_settlement_rows(output_dir, &state.events)?;
    let report = build_path_risk_oos_report(&state);
    write_json_atomic(&output_dir.join(PATH_RISK_RUNTIME_STATE_FILE), &state, true)?;
    write_json_atomic(&output_dir.join(PATH_RISK_OOS_REPORT_FILE), &report, true)?;
    Ok(PathRiskFutureUpdateResult {
        state,
        report,
        added_predictions,
        added_settlements,
    })
}

enum FrozenPathRiskInference {
    Standard(PathRiskTrainingOutput),
    Structural(PathRiskStructuralCandidateOutput),
}

impl FrozenPathRiskInference {
    fn model(&self) -> &FrozenPathRiskModel {
        match self {
            Self::Standard(artifact) => &artifact.model,
            Self::Structural(candidate) => &candidate.model,
        }
    }
}

fn load_frozen_inference(
    output_dir: &Path,
    identity: &PathRiskRuntimeIdentity,
) -> anyhow::Result<FrozenPathRiskInference> {
    let structural = identity.structural_candidate_id.is_some();
    let path = output_dir.join(if structural {
        PATH_RISK_STRUCTURAL_FROZEN_ARTIFACT_FILE
    } else {
        PATH_RISK_FROZEN_ARTIFACT_FILE
    });
    let bytes = fs::read(&path).with_context(|| format!("failed to read {}", path.display()))?;
    ensure!(
        sha256_hex(&bytes) == identity.artifact_sha256,
        "PathRisk frozen artifact hash mismatch"
    );
    if structural {
        let candidate: PathRiskStructuralCandidateOutput = serde_json::from_slice(&bytes)
            .with_context(|| format!("invalid PathRisk structural artifact {}", path.display()))?;
        ensure!(
            identity.structural_candidate_id.as_deref() == Some(candidate.candidate_id.as_str())
                && identity.structural_kind == Some(candidate.kind)
                && identity.structural_recipe.as_ref() == Some(&candidate.recipe)
                && candidate.candidate_id == identity.artifact_id
                && candidate.model.model_version == identity.model_version
                && candidate.model.training_cutoff_ms == identity.frozen_cutoff_ms,
            "PathRisk structural frozen artifact identity mismatch"
        );
        ensure!(
            candidate.kind == PathRiskVariantKind::Shape
                && candidate.blockers.is_empty()
                && candidate.model.blockers.is_empty(),
            "PathRisk structural frozen artifact is not an accepted Shape candidate"
        );
        validate_path_risk_model(&candidate.model)?;
        Ok(FrozenPathRiskInference::Structural(candidate))
    } else {
        let artifact: PathRiskTrainingOutput = serde_json::from_slice(&bytes)
            .with_context(|| format!("invalid PathRisk frozen artifact {}", path.display()))?;
        ensure!(
            artifact.artifact_id == identity.artifact_id
                && artifact.model.model_version == identity.model_version
                && artifact.model.training_cutoff_ms == identity.frozen_cutoff_ms,
            "PathRisk frozen artifact identity mismatch"
        );
        validate_path_risk_model(&artifact.model)?;
        Ok(FrozenPathRiskInference::Standard(artifact))
    }
}
