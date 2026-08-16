use std::{collections::BTreeMap, fs, path::Path};

use anyhow::{Context, ensure};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use super::{
    M2Candidate, M2FutureEvent, M2ProbabilityMetrics, load_m2_future_state, m2_probability_metrics,
};

pub const M3_V3_CALIBRATION_SCHEMA_VERSION: &str = "ten-minute-m3-calibration.v3";
pub const M3_V3_CANDIDATE_FILE: &str = "m3_calibration_v3_candidate.json";
pub const M3_V3_TRAINING_REPORT_FILE: &str = "m3_calibration_v3_training_report.json";

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct M3V3CalibrationParameters {
    pub intercept: f64,
    pub slope: f64,
    pub input_clip: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct M3V3CalibrationArtifact {
    pub schema_version: String,
    pub artifact_sha256: String,
    pub source_identity_sha256: String,
    pub source_candidate: String,
    pub source_model_version: String,
    pub frozen_cutoff_ms: i64,
    pub development_events: usize,
    pub parameters: M3V3CalibrationParameters,
    pub actionable: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct M3V3FitConfig {
    pub frozen_cutoff_ms: i64,
    pub min_events: usize,
    pub min_training_events: usize,
    pub fold_events: usize,
    pub high_confidence_threshold: f64,
    pub input_clip: f64,
    pub slope_l2_penalty: f64,
}

impl Default for M3V3FitConfig {
    fn default() -> Self {
        Self {
            frozen_cutoff_ms: i64::MAX,
            min_events: 120,
            min_training_events: 80,
            fold_events: 40,
            high_confidence_threshold: 0.70,
            input_clip: 1e-6,
            slope_l2_penalty: 1e-3,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct M3V3OofFold {
    pub train_events: usize,
    pub validation_events: usize,
    pub train_through_ms: i64,
    pub validation_start_ms: i64,
    pub validation_end_ms: i64,
    pub parameters: M3V3CalibrationParameters,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct M3V3TrainingReport {
    pub schema_version: String,
    pub source_identity_sha256: String,
    pub source_model_version: String,
    pub frozen_cutoff_ms: i64,
    pub development_events: usize,
    pub oof_events: usize,
    pub folds: Vec<M3V3OofFold>,
    pub raw_oof_metrics: M2ProbabilityMetrics,
    pub calibrated_oof_metrics: M2ProbabilityMetrics,
    pub final_parameters: M3V3CalibrationParameters,
    pub accepted: bool,
    pub blockers: Vec<String>,
    pub actionable: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct M3V3FitOutput {
    pub artifact: Option<M3V3CalibrationArtifact>,
    pub report: M3V3TrainingReport,
}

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
    crate::storage::atomic_json::write_pretty_durable(
        &output_dir.join(M3_V3_TRAINING_REPORT_FILE),
        &output.report,
    )?;
    if let Some(artifact) = &output.artifact {
        crate::storage::atomic_json::write_pretty_durable(
            &output_dir.join(M3_V3_CANDIDATE_FILE),
            artifact,
        )?;
    }
    Ok(output)
}

pub fn validate_m3_v3_calibration_artifact(
    artifact: &M3V3CalibrationArtifact,
) -> anyhow::Result<()> {
    ensure!(
        artifact.schema_version == M3_V3_CALIBRATION_SCHEMA_VERSION,
        "unsupported M3 v3 calibration schema"
    );
    ensure!(
        artifact.source_candidate == "m3_distance_shadow.v2",
        "M3 v3 source candidate mismatch"
    );
    ensure!(
        !artifact.source_identity_sha256.is_empty(),
        "M3 v3 source identity is empty"
    );
    ensure!(
        !artifact.source_model_version.is_empty(),
        "M3 v3 source model version is empty"
    );
    ensure!(artifact.frozen_cutoff_ms > 0, "M3 v3 cutoff is invalid");
    ensure!(
        artifact.development_events > 0,
        "M3 v3 development cohort is empty"
    );
    ensure!(
        !artifact.actionable,
        "M3 v3 artifact must be non-actionable"
    );
    validate_parameters(&artifact.parameters)?;
    ensure!(
        artifact.artifact_sha256 == artifact_hash(artifact)?,
        "M3 v3 artifact hash mismatch"
    );
    Ok(())
}

fn validate_parameters(parameters: &M3V3CalibrationParameters) -> anyhow::Result<()> {
    ensure!(
        parameters.intercept.is_finite(),
        "M3 v3 calibration intercept is invalid"
    );
    ensure!(
        parameters.slope.is_finite() && parameters.slope > 0.0,
        "M3 v3 calibration slope must be finite and positive"
    );
    ensure!(
        parameters.input_clip.is_finite()
            && parameters.input_clip > 0.0
            && parameters.input_clip < 0.5,
        "M3 v3 probability clip is invalid"
    );
    Ok(())
}

fn validate_fit_config(config: &M3V3FitConfig) -> anyhow::Result<()> {
    ensure!(config.frozen_cutoff_ms > 0, "M3 v3 cutoff is invalid");
    ensure!(
        config.min_events > config.min_training_events
            && config.min_training_events >= 2
            && config.fold_events > 0,
        "M3 v3 chronological fold configuration is invalid"
    );
    ensure!(
        (0.5..1.0).contains(&config.high_confidence_threshold),
        "M3 v3 high-confidence threshold is invalid"
    );
    ensure!(
        config.input_clip.is_finite() && config.input_clip > 0.0 && config.input_clip < 0.5,
        "M3 v3 input clip is invalid"
    );
    ensure!(
        config.slope_l2_penalty.is_finite() && config.slope_l2_penalty >= 0.0,
        "M3 v3 slope penalty is invalid"
    );
    Ok(())
}

fn fit_parameters(
    events: &[M2FutureEvent],
    config: &M3V3FitConfig,
) -> anyhow::Result<M3V3CalibrationParameters> {
    ensure!(
        events.len() >= 2,
        "M3 v3 calibration fit requires two events"
    );
    let logits = events
        .iter()
        .map(|event| {
            let probability = event
                .up_probability
                .clamp(config.input_clip, 1.0 - config.input_clip);
            (probability / (1.0 - probability)).ln()
        })
        .collect::<Vec<_>>();
    let up_rate =
        events.iter().filter(|event| event.actual_up).count() as f64 / events.len() as f64;
    let rate = up_rate.clamp(config.input_clip, 1.0 - config.input_clip);
    let mut intercept = (rate / (1.0 - rate)).ln();
    let mut slope = 1.0_f64;
    for _ in 0..100 {
        let mut gradient = [0.0_f64; 2];
        let mut hessian = [[0.0_f64; 2]; 2];
        for (event, logit) in events.iter().zip(&logits) {
            let probability = sigmoid(intercept + slope * logit);
            let residual = probability - f64::from(event.actual_up);
            let curvature = (probability * (1.0 - probability)).max(1e-9);
            gradient[0] += residual;
            gradient[1] += residual * logit;
            hessian[0][0] += curvature;
            hessian[0][1] += curvature * logit;
            hessian[1][0] += curvature * logit;
            hessian[1][1] += curvature * logit * logit;
        }
        gradient[1] += config.slope_l2_penalty * (slope - 1.0);
        hessian[1][1] += config.slope_l2_penalty.max(1e-9);
        let determinant = hessian[0][0] * hessian[1][1] - hessian[0][1] * hessian[1][0];
        ensure!(
            determinant.is_finite(),
            "M3 v3 calibration Hessian is invalid"
        );
        if determinant.abs() < 1e-12 {
            break;
        }
        let delta_intercept =
            (gradient[0] * hessian[1][1] - gradient[1] * hessian[0][1]) / determinant;
        let delta_slope = (hessian[0][0] * gradient[1] - hessian[1][0] * gradient[0]) / determinant;
        intercept -= delta_intercept.clamp(-5.0, 5.0);
        slope -= delta_slope.clamp(-5.0, 5.0);
        if delta_intercept.abs().max(delta_slope.abs()) < 1e-9 {
            break;
        }
    }
    let parameters = M3V3CalibrationParameters {
        intercept,
        slope,
        input_clip: config.input_clip,
    };
    validate_parameters(&parameters)?;
    Ok(parameters)
}

fn artifact_hash(artifact: &M3V3CalibrationArtifact) -> anyhow::Result<String> {
    let mut unsigned = artifact.clone();
    unsigned.artifact_sha256.clear();
    let bytes = serde_json::to_vec(&unsigned)?;
    Ok(format!("sha256:{:x}", Sha256::digest(bytes)))
}

fn sigmoid(value: f64) -> f64 {
    let value = value.clamp(-35.0, 35.0);
    if value >= 0.0 {
        1.0 / (1.0 + (-value).exp())
    } else {
        let exp = value.exp();
        exp / (1.0 + exp)
    }
}
