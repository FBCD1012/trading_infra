use super::*;

use super::fit_math::{
    artifact_hash, fit_beta_parameters, fit_parameters, fit_piecewise_parameters,
    m3_v3_1_artifact_hash, piecewise_interpolate, validate_fit_config, validate_m3_v3_1_method,
    validate_parameters, validate_probability_clip,
};

pub fn calibrate_m3_probability(
    parameters: &M3V3CalibrationParameters,
    raw_up_probability: f64,
) -> anyhow::Result<f64> {
    validate_parameters(parameters)?;
    ensure!(
        raw_up_probability.is_finite() && (0.0..=1.0).contains(&raw_up_probability),
        "M3 v3 raw probability is invalid"
    );
    let probability = raw_up_probability.clamp(parameters.input_clip, 1.0 - parameters.input_clip);
    let logit = (probability / (1.0 - probability)).ln();
    let calibrated = sigmoid(parameters.intercept + parameters.slope * logit);
    ensure!(
        calibrated.is_finite() && (0.0..1.0).contains(&calibrated),
        "M3 v3 calibrated probability is invalid"
    );
    Ok(calibrated)
}

pub fn calibrate_m3_v3_1_probability(
    method: &M3V31CalibrationMethod,
    raw_up_probability: f64,
) -> anyhow::Result<f64> {
    validate_m3_v3_1_method(method)?;
    ensure!(
        raw_up_probability.is_finite() && (0.0..=1.0).contains(&raw_up_probability),
        "M3 v3.1 raw probability is invalid"
    );
    let calibrated = match method {
        M3V31CalibrationMethod::Identity { input_clip } => {
            raw_up_probability.clamp(*input_clip, 1.0 - *input_clip)
        }
        M3V31CalibrationMethod::Platt(parameters) => {
            calibrate_m3_probability(parameters, raw_up_probability)?
        }
        M3V31CalibrationMethod::Beta(parameters) => {
            let probability =
                raw_up_probability.clamp(parameters.input_clip, 1.0 - parameters.input_clip);
            sigmoid(
                parameters.intercept + parameters.alpha * probability.ln()
                    - parameters.beta * (1.0 - probability).ln(),
            )
        }
        M3V31CalibrationMethod::MonotonePiecewise(parameters) => {
            let probability =
                raw_up_probability.clamp(parameters.input_clip, 1.0 - parameters.input_clip);
            piecewise_interpolate(parameters, probability)
        }
    };
    ensure!(
        calibrated.is_finite() && (0.0..1.0).contains(&calibrated),
        "M3 v3.1 calibrated probability is invalid"
    );
    Ok(calibrated)
}

pub fn freeze_m3_v3_1_calibration_artifact(
    source_identity_sha256: &str,
    source_model_version: &str,
    frozen_cutoff_ms: i64,
    development_events: usize,
    selected_method: M3V31CalibrationMethod,
    nested_config_sha256: &str,
) -> anyhow::Result<M3V31CalibrationArtifact> {
    ensure!(
        !source_identity_sha256.is_empty(),
        "M3 v3.1 source identity is empty"
    );
    ensure!(
        !source_model_version.is_empty(),
        "M3 v3.1 source model is empty"
    );
    ensure!(frozen_cutoff_ms > 0, "M3 v3.1 cutoff is invalid");
    ensure!(
        development_events > 0,
        "M3 v3.1 development cohort is empty"
    );
    ensure!(
        !nested_config_sha256.is_empty(),
        "M3 v3.1 nested config hash is empty"
    );
    validate_m3_v3_1_method(&selected_method)?;
    let mut artifact = M3V31CalibrationArtifact {
        schema_version: M3_V3_1_CALIBRATION_SCHEMA_VERSION.to_string(),
        artifact_sha256: String::new(),
        source_identity_sha256: source_identity_sha256.to_string(),
        source_candidate: "m3_distance_shadow.v2".to_string(),
        source_model_version: source_model_version.to_string(),
        frozen_cutoff_ms,
        development_events,
        nested_config_sha256: nested_config_sha256.to_string(),
        selected_method,
        actionable: false,
    };
    artifact.artifact_sha256 = m3_v3_1_artifact_hash(&artifact)?;
    validate_m3_v3_1_calibration_artifact(&artifact)?;
    Ok(artifact)
}

pub fn fit_m3_v3_1_method(
    events: &[M2FutureEvent],
    spec: &M3V31MethodSpec,
    input_clip: f64,
) -> anyhow::Result<M3V31CalibrationMethod> {
    validate_probability_clip(input_clip)?;
    ensure!(
        events.len() >= 2,
        "M3 v3.1 fit requires at least two events"
    );
    ensure!(
        events.iter().all(|event| {
            event.candidate == M2Candidate::M3DistanceShadow
                && !event.actionable
                && event.up_probability.is_finite()
                && (0.0..=1.0).contains(&event.up_probability)
        }),
        "M3 v3.1 fit event is invalid"
    );
    let method = match spec {
        M3V31MethodSpec::Identity => M3V31CalibrationMethod::Identity { input_clip },
        M3V31MethodSpec::Platt { slope_l2_penalty } => {
            ensure!(
                slope_l2_penalty.is_finite() && *slope_l2_penalty >= 0.0,
                "M3 v3.1 Platt penalty is invalid"
            );
            let config = M3V3FitConfig {
                input_clip,
                slope_l2_penalty: *slope_l2_penalty,
                ..M3V3FitConfig::default()
            };
            M3V31CalibrationMethod::Platt(fit_parameters(events, &config)?)
        }
        M3V31MethodSpec::Beta { l2_penalty } => {
            M3V31CalibrationMethod::Beta(fit_beta_parameters(events, input_clip, *l2_penalty)?)
        }
        M3V31MethodSpec::MonotonePiecewise { prior_strength } => {
            M3V31CalibrationMethod::MonotonePiecewise(fit_piecewise_parameters(
                events,
                input_clip,
                *prior_strength,
            )?)
        }
    };
    validate_m3_v3_1_method(&method)?;
    Ok(method)
}

pub fn m3_v3_1_candidate_blockers(
    candidate: &M2ProbabilityMetrics,
    identity: &M2ProbabilityMetrics,
    max_ece_regression: f64,
) -> Vec<String> {
    let mut blockers = Vec::new();
    if candidate.brier >= identity.brier {
        blockers.push("brier_not_better_than_identity".to_string());
    }
    if candidate.log_loss >= identity.log_loss {
        blockers.push("log_loss_not_better_than_identity".to_string());
    }
    if candidate.ece > identity.ece + max_ece_regression {
        blockers.push("ece_worse_than_identity".to_string());
    }
    blockers
}

pub fn fit_m3_v3_1_nested(
    events: &[M2FutureEvent],
    source_identity_sha256: &str,
    config: &M3V31NestedConfig,
) -> anyhow::Result<M3V31NestedFitOutput> {
    validate_m3_v3_1_nested_inputs(events, source_identity_sha256, config)?;
    let source_model_version = events[0].model_version.clone();
    let mut folds = Vec::new();
    let mut raw_outer = Vec::new();
    let mut challenger_outer = Vec::new();
    let mut validation_start = config.outer_initial_training_events;
    while validation_start < events.len() {
        let validation_end = (validation_start + config.outer_fold_events).min(events.len());
        let (selected_spec, inner_candidates) =
            select_m3_v3_1_spec(&events[..validation_start], config)?;
        let selected_method = fit_m3_v3_1_method(
            &events[..validation_start],
            &selected_spec,
            config.input_clip,
        )?;
        let train_through_ms = events[validation_start - 1].target_settlement_ms;
        let validation_start_ms = events[validation_start].target_settlement_ms;
        ensure!(
            train_through_ms < validation_start_ms,
            "M3 v3.1 outer OOF fold leaks future targets"
        );
        for event in &events[validation_start..validation_end] {
            raw_outer.push((
                event.target_settlement_ms,
                event.up_probability,
                event.actual_up,
            ));
            challenger_outer.push((
                event.target_settlement_ms,
                calibrate_m3_v3_1_probability(&selected_method, event.up_probability)?,
                event.actual_up,
            ));
        }
        folds.push(M3V31OuterFold {
            train_events: validation_start,
            validation_events: validation_end - validation_start,
            train_through_ms,
            validation_start_ms,
            validation_end_ms: events[validation_end - 1].target_settlement_ms,
            selected_method_name: selected_spec.name().to_string(),
            selected_spec,
            inner_candidates,
        });
        validation_start = validation_end;
    }
    ensure!(
        folds.len() >= 2 && !raw_outer.is_empty(),
        "M3 v3.1 requires at least two outer OOF folds"
    );

    let raw_outer_metrics = m2_probability_metrics(&raw_outer, config.high_confidence_threshold)?;
    let challenger_outer_metrics =
        m2_probability_metrics(&challenger_outer, config.high_confidence_threshold)?;
    let raw_outer_reliability = m3_v3_1_reliability_bins(&raw_outer);
    let challenger_outer_reliability = m3_v3_1_reliability_bins(&challenger_outer);
    let (selected_final_spec, final_candidates) = select_m3_v3_1_spec(events, config)?;
    let selected_fitted_outer_folds = folds
        .iter()
        .filter(|fold| fold.selected_spec != M3V31MethodSpec::Identity)
        .count();
    let mut blockers = m3_v3_1_candidate_blockers(
        &challenger_outer_metrics,
        &raw_outer_metrics,
        config.max_ece_regression,
    )
    .into_iter()
    .map(|blocker| format!("outer_oof_{blocker}"))
    .collect::<Vec<_>>();
    if selected_fitted_outer_folds < config.min_selected_fitted_outer_folds {
        blockers.push("insufficient_fitted_outer_fold_selections".to_string());
    }
    if selected_final_spec == M3V31MethodSpec::Identity {
        blockers.push("final_selection_is_identity".to_string());
    }
    let accepted = blockers.is_empty();
    let artifact = if accepted {
        let selected_method = fit_m3_v3_1_method(events, &selected_final_spec, config.input_clip)?;
        Some(freeze_m3_v3_1_calibration_artifact(
            source_identity_sha256,
            &source_model_version,
            config.frozen_cutoff_ms,
            events.len(),
            selected_method,
            &m3_v3_1_nested_config_hash(config)?,
        )?)
    } else {
        None
    };
    Ok(M3V31NestedFitOutput {
        artifact,
        report: M3V31NestedTrainingReport {
            schema_version: M3_V3_1_CALIBRATION_SCHEMA_VERSION.to_string(),
            source_identity_sha256: source_identity_sha256.to_string(),
            source_model_version,
            frozen_cutoff_ms: config.frozen_cutoff_ms,
            development_events: events.len(),
            outer_oof_events: raw_outer.len(),
            folds,
            raw_outer_metrics,
            challenger_outer_metrics,
            raw_outer_reliability,
            challenger_outer_reliability,
            selected_final_spec,
            final_candidates,
            selected_fitted_outer_folds,
            accepted,
            blockers,
            actionable: false,
        },
    })
}

pub fn fit_m3_v3_1_from_v2_source(
    source_dir: &Path,
    output_dir: &Path,
    config: &M3V31NestedConfig,
) -> anyhow::Result<M3V31NestedFitOutput> {
    ensure!(
        !output_dir.exists()
            || fs::read_dir(output_dir)
                .with_context(|| format!("failed to inspect {}", output_dir.display()))?
                .next()
                .is_none(),
        "M3 v3.1 calibration output directory is not empty"
    );
    let state = load_m2_future_state(source_dir)?;
    let source_model = state
        .identity
        .models
        .iter()
        .find(|model| model.candidate == M2Candidate::M3DistanceShadow)
        .context("M3 v3.1 source identity has no M3 model")?;
    let mut by_id = BTreeMap::<String, M2FutureEvent>::new();
    for event in state.events.into_iter().filter(|event| {
        event.candidate == M2Candidate::M3DistanceShadow
            && event.target_settlement_ms <= config.frozen_cutoff_ms
    }) {
        ensure!(
            event.model_version == source_model.model_version,
            "M3 v3.1 source event model version mismatch"
        );
        if let Some(existing) = by_id.get(&event.event_cluster_id) {
            ensure!(
                existing == &event,
                "M3 v3.1 source has conflicting duplicate event"
            );
            continue;
        }
        by_id.insert(event.event_cluster_id.clone(), event);
    }
    let mut events = by_id.into_values().collect::<Vec<_>>();
    events.sort_by(|left, right| {
        left.target_settlement_ms
            .cmp(&right.target_settlement_ms)
            .then_with(|| left.event_cluster_id.cmp(&right.event_cluster_id))
    });
    let output = fit_m3_v3_1_nested(&events, &state.identity.identity_sha256, config)?;
    fs::create_dir_all(output_dir)
        .with_context(|| format!("failed to create {}", output_dir.display()))?;
    trading_infra::storage::atomic_json::write_pretty_durable(
        &output_dir.join(M3_V3_1_TRAINING_REPORT_FILE),
        &output.report,
    )?;
    if let Some(artifact) = &output.artifact {
        trading_infra::storage::atomic_json::write_pretty_durable(
            &output_dir.join(M3_V3_1_CANDIDATE_FILE),
            artifact,
        )?;
    }
    Ok(output)
}

fn m3_v3_1_reliability_bins(predictions: &[(i64, f64, bool)]) -> Vec<M3V31ReliabilityBin> {
    let mut bins = [(0_usize, 0.0_f64, 0.0_f64); 10];
    for (_, probability, actual_up) in predictions {
        let index = (probability * 10.0).floor().clamp(0.0, 9.0) as usize;
        bins[index].0 += 1;
        bins[index].1 += probability;
        bins[index].2 += f64::from(*actual_up);
    }
    bins.into_iter()
        .enumerate()
        .filter_map(|(index, (events, prediction_sum, actual_sum))| {
            if events == 0 {
                return None;
            }
            let count = events as f64;
            let mean_prediction = prediction_sum / count;
            let actual_up_rate = actual_sum / count;
            Some(M3V31ReliabilityBin {
                lower: index as f64 / 10.0,
                upper: (index + 1) as f64 / 10.0,
                events,
                mean_prediction,
                actual_up_rate,
                absolute_gap: (mean_prediction - actual_up_rate).abs(),
            })
        })
        .collect()
}

fn select_m3_v3_1_spec(
    events: &[M2FutureEvent],
    config: &M3V31NestedConfig,
) -> anyhow::Result<(M3V31MethodSpec, Vec<M3V31CandidateEvaluation>)> {
    ensure!(
        events.len() > config.inner_initial_training_events,
        "M3 v3.1 inner OOF cohort is insufficient"
    );
    let mut evaluations = Vec::with_capacity(config.method_specs.len());
    for spec in &config.method_specs {
        let mut predictions = Vec::new();
        let mut validation_start = config.inner_initial_training_events;
        while validation_start < events.len() {
            let validation_end = (validation_start + config.inner_fold_events).min(events.len());
            let method = fit_m3_v3_1_method(&events[..validation_start], spec, config.input_clip)?;
            for event in &events[validation_start..validation_end] {
                predictions.push((
                    event.target_settlement_ms,
                    calibrate_m3_v3_1_probability(&method, event.up_probability)?,
                    event.actual_up,
                ));
            }
            validation_start = validation_end;
        }
        let metrics = m2_probability_metrics(&predictions, config.high_confidence_threshold)?;
        evaluations.push(M3V31CandidateEvaluation {
            spec: spec.clone(),
            metrics,
            eligible: false,
            blockers: Vec::new(),
        });
    }
    let identity_index = evaluations
        .iter()
        .position(|candidate| candidate.spec == M3V31MethodSpec::Identity)
        .context("M3 v3.1 method list must contain Identity")?;
    let identity_metrics = evaluations[identity_index].metrics.clone();
    for evaluation in &mut evaluations {
        if evaluation.spec == M3V31MethodSpec::Identity {
            evaluation.eligible = true;
        } else {
            evaluation.blockers = m3_v3_1_candidate_blockers(
                &evaluation.metrics,
                &identity_metrics,
                config.max_ece_regression,
            );
            evaluation.eligible = evaluation.blockers.is_empty();
        }
    }
    let selected = evaluations
        .iter()
        .enumerate()
        .filter(|(_, evaluation)| evaluation.eligible)
        .min_by(|(left_index, left), (right_index, right)| {
            left.metrics
                .log_loss
                .total_cmp(&right.metrics.log_loss)
                .then_with(|| left.metrics.brier.total_cmp(&right.metrics.brier))
                .then_with(|| left_index.cmp(right_index))
        })
        .map(|(_, evaluation)| evaluation.spec.clone())
        .context("M3 v3.1 has no eligible calibration method")?;
    Ok((selected, evaluations))
}

fn validate_m3_v3_1_nested_inputs(
    events: &[M2FutureEvent],
    source_identity_sha256: &str,
    config: &M3V31NestedConfig,
) -> anyhow::Result<()> {
    ensure!(
        !source_identity_sha256.is_empty(),
        "M3 v3.1 source identity is empty"
    );
    validate_probability_clip(config.input_clip)?;
    ensure!(
        config.min_events >= 2
            && events.len() >= config.min_events
            && config.outer_initial_training_events > config.inner_initial_training_events
            && config.outer_initial_training_events < events.len()
            && config.outer_fold_events > 0
            && config.inner_initial_training_events >= 2
            && config.inner_fold_events > 0,
        "M3 v3.1 nested fold configuration is invalid"
    );
    ensure!(
        (0.5..1.0).contains(&config.high_confidence_threshold),
        "M3 v3.1 high-confidence threshold is invalid"
    );
    ensure!(
        config.max_ece_regression.is_finite() && config.max_ece_regression >= 0.0,
        "M3 v3.1 ECE tolerance is invalid"
    );
    ensure!(
        config.min_selected_fitted_outer_folds > 0 && !config.method_specs.is_empty(),
        "M3 v3.1 candidate configuration is empty"
    );
    ensure!(
        config
            .method_specs
            .iter()
            .filter(|spec| **spec == M3V31MethodSpec::Identity)
            .count()
            == 1,
        "M3 v3.1 candidate configuration requires one Identity"
    );
    ensure!(
        events.iter().all(|event| {
            event.candidate == M2Candidate::M3DistanceShadow
                && !event.actionable
                && event.target_settlement_ms <= config.frozen_cutoff_ms
                && event.up_probability.is_finite()
                && (0.0..=1.0).contains(&event.up_probability)
        }),
        "M3 v3.1 development event is invalid or after cutoff"
    );
    ensure!(
        events.windows(2).all(|pair| {
            pair[0].target_settlement_ms < pair[1].target_settlement_ms
                && pair[0].event_cluster_id != pair[1].event_cluster_id
        }),
        "M3 v3.1 development events must have unique strictly increasing targets"
    );
    let source_model_version = &events[0].model_version;
    ensure!(
        !source_model_version.is_empty()
            && events
                .iter()
                .all(|event| event.model_version == *source_model_version),
        "M3 v3.1 source model version mismatch"
    );
    Ok(())
}

fn m3_v3_1_nested_config_hash(config: &M3V31NestedConfig) -> anyhow::Result<String> {
    let encoded = serde_json::to_vec(config).context("failed to encode M3 v3.1 nested config")?;
    Ok(sha256_prefixed(&encoded))
}

pub fn validate_m3_v3_1_calibration_artifact(
    artifact: &M3V31CalibrationArtifact,
) -> anyhow::Result<()> {
    ensure!(
        artifact.schema_version == M3_V3_1_CALIBRATION_SCHEMA_VERSION,
        "unsupported M3 v3.1 calibration schema"
    );
    ensure!(
        !artifact.source_identity_sha256.is_empty(),
        "M3 v3.1 source identity is empty"
    );
    ensure!(
        artifact.source_candidate == "m3_distance_shadow.v2",
        "M3 v3.1 source candidate mismatch"
    );
    ensure!(
        !artifact.source_model_version.is_empty(),
        "M3 v3.1 source model is empty"
    );
    ensure!(artifact.frozen_cutoff_ms > 0, "M3 v3.1 cutoff is invalid");
    ensure!(
        artifact.development_events > 0,
        "M3 v3.1 development cohort is empty"
    );
    ensure!(
        !artifact.nested_config_sha256.is_empty(),
        "M3 v3.1 nested config hash is empty"
    );
    ensure!(
        !artifact.actionable,
        "M3 v3.1 artifact must be non-actionable"
    );
    validate_m3_v3_1_method(&artifact.selected_method)?;
    ensure!(
        artifact.artifact_sha256 == m3_v3_1_artifact_hash(artifact)?,
        "M3 v3.1 artifact hash mismatch"
    );
    Ok(())
}

pub fn freeze_m3_v3_calibration_artifact(
    source_identity_sha256: &str,
    source_model_version: &str,
    frozen_cutoff_ms: i64,
    development_events: usize,
    parameters: M3V3CalibrationParameters,
) -> anyhow::Result<M3V3CalibrationArtifact> {
    ensure!(
        !source_identity_sha256.is_empty(),
        "M3 v3 source identity is empty"
    );
    ensure!(
        !source_model_version.is_empty(),
        "M3 v3 source model version is empty"
    );
    ensure!(frozen_cutoff_ms > 0, "M3 v3 cutoff is invalid");
    ensure!(development_events > 0, "M3 v3 development cohort is empty");
    validate_parameters(&parameters)?;
    let mut artifact = M3V3CalibrationArtifact {
        schema_version: M3_V3_CALIBRATION_SCHEMA_VERSION.to_string(),
        artifact_sha256: String::new(),
        source_identity_sha256: source_identity_sha256.to_string(),
        source_candidate: "m3_distance_shadow.v2".to_string(),
        source_model_version: source_model_version.to_string(),
        frozen_cutoff_ms,
        development_events,
        parameters,
        actionable: false,
    };
    artifact.artifact_sha256 = artifact_hash(&artifact)?;
    validate_m3_v3_calibration_artifact(&artifact)?;
    Ok(artifact)
}

pub fn fit_m3_v3_calibrator(
    events: &[M2FutureEvent],
    source_identity_sha256: &str,
    config: &M3V3FitConfig,
) -> anyhow::Result<M3V3FitOutput> {
    validate_fit_config(config)?;
    ensure!(
        !source_identity_sha256.is_empty(),
        "M3 v3 source identity is empty"
    );
    ensure!(
        events.len() >= config.min_events,
        "M3 v3 development events are insufficient"
    );
    ensure!(
        events
            .iter()
            .all(|event| event.candidate == M2Candidate::M3DistanceShadow),
        "M3 v3 development cohort contains another candidate"
    );
    ensure!(
        events.iter().all(|event| {
            !event.actionable
                && event.up_probability.is_finite()
                && (0.0..=1.0).contains(&event.up_probability)
                && event.target_settlement_ms <= config.frozen_cutoff_ms
        }),
        "M3 v3 development event is invalid or after cutoff"
    );
    ensure!(
        events.windows(2).all(|pair| {
            pair[0].target_settlement_ms < pair[1].target_settlement_ms
                && pair[0].event_cluster_id != pair[1].event_cluster_id
        }),
        "M3 v3 development events must have unique strictly increasing targets"
    );
    let source_model_version = events[0].model_version.clone();
    ensure!(
        !source_model_version.is_empty()
            && events
                .iter()
                .all(|event| event.model_version == source_model_version),
        "M3 v3 source model version mismatch"
    );

    let mut folds = Vec::new();
    let mut raw_oof = Vec::new();
    let mut calibrated_oof = Vec::new();
    let mut validation_start = config.min_training_events;
    while validation_start < events.len() {
        let validation_end = (validation_start + config.fold_events).min(events.len());
        let parameters = fit_parameters(&events[..validation_start], config)?;
        let train_through_ms = events[validation_start - 1].target_settlement_ms;
        let validation_start_ms = events[validation_start].target_settlement_ms;
        ensure!(
            train_through_ms < validation_start_ms,
            "M3 v3 OOF fold leaks future targets"
        );
        for event in &events[validation_start..validation_end] {
            raw_oof.push((
                event.target_settlement_ms,
                event.up_probability,
                event.actual_up,
            ));
            calibrated_oof.push((
                event.target_settlement_ms,
                calibrate_m3_probability(&parameters, event.up_probability)?,
                event.actual_up,
            ));
        }
        folds.push(M3V3OofFold {
            train_events: validation_start,
            validation_events: validation_end - validation_start,
            train_through_ms,
            validation_start_ms,
            validation_end_ms: events[validation_end - 1].target_settlement_ms,
            parameters,
        });
        validation_start = validation_end;
    }
    ensure!(
        !folds.is_empty() && !raw_oof.is_empty(),
        "M3 v3 has no chronological OOF folds"
    );

    let raw_oof_metrics = m2_probability_metrics(&raw_oof, config.high_confidence_threshold)?;
    let calibrated_oof_metrics =
        m2_probability_metrics(&calibrated_oof, config.high_confidence_threshold)?;
    let final_parameters = fit_parameters(events, config)?;
    let mut blockers = Vec::new();
    if calibrated_oof_metrics.brier >= raw_oof_metrics.brier {
        blockers.push("oof_brier_not_improved".to_string());
    }
    if calibrated_oof_metrics.log_loss >= raw_oof_metrics.log_loss {
        blockers.push("oof_log_loss_not_improved".to_string());
    }
    if !final_parameters.slope.is_finite() || final_parameters.slope <= 0.0 {
        blockers.push("calibration_slope_not_positive".to_string());
    }
    let accepted = blockers.is_empty();
    let artifact = if accepted {
        Some(freeze_m3_v3_calibration_artifact(
            source_identity_sha256,
            &source_model_version,
            config.frozen_cutoff_ms,
            events.len(),
            final_parameters,
        )?)
    } else {
        None
    };
    Ok(M3V3FitOutput {
        artifact,
        report: M3V3TrainingReport {
            schema_version: M3_V3_CALIBRATION_SCHEMA_VERSION.to_string(),
            source_identity_sha256: source_identity_sha256.to_string(),
            source_model_version,
            frozen_cutoff_ms: config.frozen_cutoff_ms,
            development_events: events.len(),
            oof_events: raw_oof.len(),
            folds,
            raw_oof_metrics,
            calibrated_oof_metrics,
            final_parameters,
            accepted,
            blockers,
            actionable: false,
        },
    })
}

pub fn fit_m3_v3_from_v2_source(
    source_dir: &Path,
    output_dir: &Path,
    config: &M3V3FitConfig,
) -> anyhow::Result<M3V3FitOutput> {
    ensure!(
        !output_dir.exists()
            || fs::read_dir(output_dir)
                .with_context(|| format!("failed to inspect {}", output_dir.display()))?
                .next()
                .is_none(),
        "M3 v3 calibration output directory is not empty"
    );
    let state = load_m2_future_state(source_dir)?;
    let source_model = state
        .identity
        .models
        .iter()
        .find(|model| model.candidate == M2Candidate::M3DistanceShadow)
        .context("M3 v3 source identity has no M3 model")?;
    let mut by_id = BTreeMap::<String, M2FutureEvent>::new();
    for event in state.events.into_iter().filter(|event| {
        event.candidate == M2Candidate::M3DistanceShadow
            && event.target_settlement_ms <= config.frozen_cutoff_ms
    }) {
        ensure!(
            event.model_version == source_model.model_version,
            "M3 v3 source event model version mismatch"
        );
        if let Some(existing) = by_id.get(&event.event_cluster_id) {
            ensure!(
                existing == &event,
                "M3 v3 source has conflicting duplicate event"
            );
            continue;
        }
        by_id.insert(event.event_cluster_id.clone(), event);
    }
    let mut events = by_id.into_values().collect::<Vec<_>>();
    events.sort_by(|left, right| {
        left.target_settlement_ms
            .cmp(&right.target_settlement_ms)
            .then_with(|| left.event_cluster_id.cmp(&right.event_cluster_id))
    });
    let output = fit_m3_v3_calibrator(&events, &state.identity.identity_sha256, config)?;
    fs::create_dir_all(output_dir)
        .with_context(|| format!("failed to create {}", output_dir.display()))?;
    trading_infra::storage::atomic_json::write_pretty_durable(
        &output_dir.join(M3_V3_TRAINING_REPORT_FILE),
        &output.report,
    )?;
    if let Some(artifact) = &output.artifact {
        trading_infra::storage::atomic_json::write_pretty_durable(
            &output_dir.join(M3_V3_CANDIDATE_FILE),
            artifact,
        )?;
    }
    Ok(output)
}
