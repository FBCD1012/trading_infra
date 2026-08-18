use std::{
    collections::{BTreeMap, BTreeSet},
    fs::{self, OpenOptions},
    io::{BufRead, BufReader, Write},
    path::{Path, PathBuf},
};

use anyhow::{Context, ensure};
use chrono::Utc;
use serde::{Deserialize, Serialize};

use crate::research::oos_kernel::sha256_hex;

use super::dataset::{csv_field, csv_indexes, load_snapshots, parse_timestamp_ms, split_csv_line};
use super::{
    FrozenPathRiskModel, PathDistributionPrediction, PathRiskDatasetConfig, PathRiskDatasetRow,
    PathRiskFeatureRecipe, PathRiskModelState, PathRiskPhase, PathRiskStructuralCandidateOutput,
    PathRiskTrainingOutput, PathRiskVariantKind, build_path_risk_dataset, load_path_risk_artifact,
    load_path_risk_structural_candidate, predict_path_distribution,
    predict_path_risk_structural_candidate, validate_path_risk_model,
};

pub const PATH_RISK_RUNTIME_SCHEMA_VERSION: &str = "ten-minute-path-risk-runtime.v1";
pub const PATH_RISK_IDENTITY_FILE: &str = "path_risk_identity_v1.json";
pub const PATH_RISK_RUNTIME_STATE_FILE: &str = "path_risk_runtime_state_v1.json";
pub const PATH_RISK_PREDICTIONS_FILE: &str = "path_risk_predictions_v1.csv";
pub const PATH_RISK_SETTLEMENTS_FILE: &str = "path_risk_settlements_v1.csv";
pub const PATH_RISK_COVERAGE_SETTLEMENTS_FILE: &str = "path_risk_coverage_settlements_v2.csv";
pub const PATH_RISK_OOS_REPORT_FILE: &str = "path_risk_oos_report_v1.json";
pub const PATH_RISK_RUNTIME_LOCK_FILE: &str = "path_risk_runtime_v1.lock";
pub const PATH_RISK_STRUCTURAL_FROZEN_ARTIFACT_FILE: &str = "path_risk_structural_frozen_v1.json";
const PATH_RISK_FROZEN_ARTIFACT_FILE: &str = "path_risk_frozen_v1.json";
const TEN_MINUTE_SAMPLE_SCHEMA: &str = "ten_minute_pricing_sample.v4";
const PREDICTION_HEADER: &str = "window_id,phase,scheduled_observation_ms,predicted_at_ms,snapshot_time_ms,snapshot_age_ms,observation_id,observation_price,distribution_json,actionable";
const SETTLEMENT_HEADER: &str = "window_id,phase,settled_at_ms,max_up_bps,max_down_bps,max_up_offset_ms,max_down_offset_ms,first_material_side,coverage_json,actionable";
const COVERAGE_SETTLEMENT_SCHEMA_VERSION: &str = "ten-minute-path-risk-coverage-settlement.v2";
const COVERAGE_SETTLEMENT_HEADER: &str = "schema_version,window_id,phase,model_version,scheduled_observation_ms,predicted_at_ms,snapshot_time_ms,snapshot_age_ms,observation_id,observation_price,settled_at_ms,upper_p50_bps,upper_p80_bps,upper_p95_bps,lower_p50_bps,lower_p80_bps,lower_p95_bps,max_up_bps,max_down_bps,max_up_offset_ms,max_down_offset_ms,first_material_side,p80_coverage_status,p80_breach_sides,upper_bucket,lower_bucket,interpretation,actionable";

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PathRiskFutureConfig {
    pub dataset: PathRiskDatasetConfig,
    pub observation_grace_ms: i64,
}

impl Default for PathRiskFutureConfig {
    fn default() -> Self {
        Self {
            dataset: PathRiskDatasetConfig::default(),
            observation_grace_ms: 5_000,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PathRiskRuntimeIdentity {
    pub schema_version: String,
    pub identity_sha256: String,
    pub artifact_sha256: String,
    pub artifact_id: String,
    pub model_version: String,
    pub frozen_cutoff_ms: i64,
    pub samples_path: PathBuf,
    pub markouts_path: PathBuf,
    pub microstructure_path: PathBuf,
    pub config: PathRiskFutureConfig,
    pub created_at_ms: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub structural_candidate_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub structural_kind: Option<PathRiskVariantKind>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub structural_recipe: Option<PathRiskFeatureRecipe>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub oos_start_window_ms: Option<i64>,
    pub actionable: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PathRiskRuntimeState {
    pub schema_version: String,
    pub identity_sha256: String,
    pub updated_at_ms: i64,
    pub events: Vec<PathRiskRuntimeEvent>,
    pub actionable: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PathRiskPhaseOosReport {
    pub phase: PathRiskPhase,
    pub predictions: usize,
    pub settlements: usize,
    pub upper_p50_coverage: Option<f64>,
    pub upper_p80_coverage: Option<f64>,
    pub upper_p95_coverage: Option<f64>,
    pub lower_p50_coverage: Option<f64>,
    pub lower_p80_coverage: Option<f64>,
    pub lower_p95_coverage: Option<f64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PathRiskOosReport {
    pub schema_version: String,
    pub identity_sha256: String,
    pub independent_windows: usize,
    pub phase_reports: Vec<PathRiskPhaseOosReport>,
    pub rejection_counts: BTreeMap<String, usize>,
    pub actionable: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct PathRiskFutureUpdateResult {
    pub state: PathRiskRuntimeState,
    pub report: PathRiskOosReport,
    pub added_predictions: usize,
    pub added_settlements: usize,
}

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

pub fn load_path_risk_runtime_identity(
    output_dir: &Path,
) -> anyhow::Result<PathRiskRuntimeIdentity> {
    let path = output_dir.join(PATH_RISK_IDENTITY_FILE);
    let identity: PathRiskRuntimeIdentity = load_json(&path)?;
    ensure!(
        identity.schema_version == PATH_RISK_RUNTIME_SCHEMA_VERSION && !identity.actionable,
        "unsupported or actionable PathRisk identity"
    );
    ensure!(
        identity.identity_sha256 == identity_hash(&identity)?,
        "PathRisk identity hash mismatch"
    );
    Ok(identity)
}

pub fn load_path_risk_runtime_state(output_dir: &Path) -> anyhow::Result<PathRiskRuntimeState> {
    let path = output_dir.join(PATH_RISK_RUNTIME_STATE_FILE);
    let state: PathRiskRuntimeState = load_json(&path)?;
    ensure!(
        state.schema_version == PATH_RISK_RUNTIME_SCHEMA_VERSION && !state.actionable,
        "unsupported or actionable PathRisk runtime state"
    );
    for event in &state.events {
        validate_runtime_event(event)?;
    }
    Ok(state)
}

pub fn load_path_risk_oos_report(output_dir: &Path) -> anyhow::Result<PathRiskOosReport> {
    let path = output_dir.join(PATH_RISK_OOS_REPORT_FILE);
    let report: PathRiskOosReport = load_json(&path)?;
    ensure!(
        report.schema_version == PATH_RISK_RUNTIME_SCHEMA_VERSION && !report.actionable,
        "unsupported or actionable PathRisk OOS report"
    );
    Ok(report)
}

pub fn build_path_risk_oos_report(state: &PathRiskRuntimeState) -> PathRiskOosReport {
    let phase_reports = PathRiskPhase::ALL
        .into_iter()
        .map(|phase| {
            let states = state
                .events
                .iter()
                .filter_map(|event| event.phases.get(&phase))
                .collect::<Vec<_>>();
            let settlements = states
                .iter()
                .filter_map(|phase_state| phase_state.settlement.as_ref())
                .collect::<Vec<_>>();
            let ratio = |pick: fn(&PathRiskRuntimeSettlement) -> bool| {
                (!settlements.is_empty()).then(|| {
                    settlements
                        .iter()
                        .filter(|settlement| pick(settlement))
                        .count() as f64
                        / settlements.len() as f64
                })
            };
            PathRiskPhaseOosReport {
                phase,
                predictions: states
                    .iter()
                    .filter(|state| state.prediction.is_some())
                    .count(),
                settlements: settlements.len(),
                upper_p50_coverage: ratio(|value| value.upper_p50_covered),
                upper_p80_coverage: ratio(|value| value.upper_p80_covered),
                upper_p95_coverage: ratio(|value| value.upper_p95_covered),
                lower_p50_coverage: ratio(|value| value.lower_p50_covered),
                lower_p80_coverage: ratio(|value| value.lower_p80_covered),
                lower_p95_coverage: ratio(|value| value.lower_p95_covered),
            }
        })
        .collect();
    let mut rejection_counts = BTreeMap::new();
    for reason in state.events.iter().flat_map(|event| {
        event
            .phases
            .values()
            .filter_map(|phase| phase.reason.as_deref())
    }) {
        *rejection_counts.entry(reason.to_string()).or_insert(0) += 1;
    }
    PathRiskOosReport {
        schema_version: PATH_RISK_RUNTIME_SCHEMA_VERSION.into(),
        identity_sha256: state.identity_sha256.clone(),
        independent_windows: state.events.len(),
        phase_reports,
        rejection_counts,
        actionable: false,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PathRiskLiveLifecycle {
    WaitingForObservation,
    Predicted,
    Settled,
    NotEvaluable,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PathRiskLiveAnchor {
    pub window_id: String,
    pub anchor_sample_time_ms: i64,
    pub window_start_ms: i64,
    pub target_settlement_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PathRiskLiveSnapshot {
    pub observation_id: String,
    pub sample_time_ms: i64,
    pub price: f64,
    pub price_source: String,
    pub high_confidence: bool,
    pub execution_grade: bool,
    pub feature_values: Vec<Option<f64>>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PathRiskRuntimePrediction {
    pub scheduled_observation_ms: i64,
    pub predicted_at_ms: i64,
    pub snapshot_time_ms: i64,
    pub snapshot_age_ms: i64,
    pub observation_id: String,
    pub observation_price: f64,
    pub distribution: PathDistributionPrediction,
    pub actionable: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PathRiskRuntimeSettlement {
    pub settled_at_ms: i64,
    pub max_up_bps: f64,
    pub max_down_bps: f64,
    pub max_up_offset_ms: i64,
    pub max_down_offset_ms: i64,
    pub first_material_side: String,
    pub upper_p50_covered: bool,
    pub upper_p80_covered: bool,
    pub upper_p95_covered: bool,
    pub lower_p50_covered: bool,
    pub lower_p80_covered: bool,
    pub lower_p95_covered: bool,
    pub actionable: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PathRiskRuntimePhaseState {
    pub phase: PathRiskPhase,
    pub lifecycle: PathRiskLiveLifecycle,
    pub scheduled_observation_ms: i64,
    pub prediction: Option<PathRiskRuntimePrediction>,
    pub settlement: Option<PathRiskRuntimeSettlement>,
    pub reason: Option<String>,
    pub actionable: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PathRiskRuntimeEvent {
    pub schema_version: String,
    pub window_id: String,
    pub anchor_sample_time_ms: i64,
    pub window_start_ms: i64,
    pub target_settlement_ms: i64,
    pub phases: BTreeMap<PathRiskPhase, PathRiskRuntimePhaseState>,
    pub actionable: bool,
}

pub fn initialize_path_risk_runtime_event(
    anchor: PathRiskLiveAnchor,
    model: &FrozenPathRiskModel,
) -> anyhow::Result<PathRiskRuntimeEvent> {
    validate_path_risk_model(model)?;
    ensure!(
        !anchor.window_id.is_empty(),
        "PathRisk live window id is empty"
    );
    ensure!(
        anchor.target_settlement_ms == anchor.window_start_ms + 600_000,
        "PathRisk live target is not a ten-minute boundary"
    );
    ensure!(
        (anchor.window_start_ms..=anchor.window_start_ms + 10_000)
            .contains(&anchor.anchor_sample_time_ms),
        "PathRisk live anchor is not causal"
    );
    ensure!(
        anchor.window_start_ms > model.training_cutoff_ms,
        "PathRisk live event is not strictly post-cutoff"
    );
    ensure!(
        PathRiskPhase::ALL.iter().all(|phase| model
            .phase_models
            .iter()
            .any(|phase_model| phase_model.phase == *phase)),
        "PathRisk live model must contain both fixed phases"
    );
    let phases = PathRiskPhase::ALL
        .into_iter()
        .map(|phase| {
            (
                phase,
                PathRiskRuntimePhaseState {
                    phase,
                    lifecycle: PathRiskLiveLifecycle::WaitingForObservation,
                    scheduled_observation_ms: anchor.window_start_ms + phase.elapsed_ms(),
                    prediction: None,
                    settlement: None,
                    reason: None,
                    actionable: false,
                },
            )
        })
        .collect();
    Ok(PathRiskRuntimeEvent {
        schema_version: PATH_RISK_RUNTIME_SCHEMA_VERSION.into(),
        window_id: anchor.window_id,
        anchor_sample_time_ms: anchor.anchor_sample_time_ms,
        window_start_ms: anchor.window_start_ms,
        target_settlement_ms: anchor.target_settlement_ms,
        phases,
        actionable: false,
    })
}

pub fn advance_path_risk_runtime_event(
    event: &mut PathRiskRuntimeEvent,
    now_ms: i64,
    snapshots: &[PathRiskLiveSnapshot],
    model: &FrozenPathRiskModel,
    max_snapshot_age_ms: i64,
    observation_grace_ms: i64,
) -> anyhow::Result<usize> {
    validate_path_risk_model(model)?;
    advance_path_risk_runtime_event_with(
        event,
        now_ms,
        snapshots,
        max_snapshot_age_ms,
        observation_grace_ms,
        |phase, values| predict_path_distribution(model, phase, values),
    )
}

pub fn advance_path_risk_structural_runtime_event(
    event: &mut PathRiskRuntimeEvent,
    now_ms: i64,
    snapshots: &[PathRiskLiveSnapshot],
    candidate: &PathRiskStructuralCandidateOutput,
    max_snapshot_age_ms: i64,
    observation_grace_ms: i64,
) -> anyhow::Result<usize> {
    ensure!(
        candidate.kind == PathRiskVariantKind::Shape
            && candidate.recipe.kind == PathRiskVariantKind::Shape
            && candidate.blockers.is_empty()
            && candidate.model.blockers.is_empty(),
        "PathRisk structural runtime requires a passed Shape candidate"
    );
    validate_path_risk_model(&candidate.model)?;
    let raw_names = super::PATH_RISK_FEATURE_NAMES
        .iter()
        .map(|name| (*name).to_string())
        .collect::<Vec<_>>();
    advance_path_risk_runtime_event_with(
        event,
        now_ms,
        snapshots,
        max_snapshot_age_ms,
        observation_grace_ms,
        |phase, values| {
            predict_path_risk_structural_candidate(candidate, phase, &raw_names, values)
        },
    )
}

fn advance_path_risk_runtime_event_with<F>(
    event: &mut PathRiskRuntimeEvent,
    now_ms: i64,
    snapshots: &[PathRiskLiveSnapshot],
    max_snapshot_age_ms: i64,
    observation_grace_ms: i64,
    mut predict: F,
) -> anyhow::Result<usize>
where
    F: FnMut(PathRiskPhase, &[Option<f64>]) -> anyhow::Result<PathDistributionPrediction>,
{
    validate_runtime_event(event)?;
    ensure!(
        max_snapshot_age_ms >= 0 && observation_grace_ms >= 0,
        "PathRisk live tolerances are invalid"
    );
    let mut added = 0;
    for phase in PathRiskPhase::ALL {
        let state = event
            .phases
            .get(&phase)
            .with_context(|| format!("PathRisk runtime is missing phase {phase:?}"))?;
        if state.prediction.is_some()
            || state.lifecycle == PathRiskLiveLifecycle::NotEvaluable
            || now_ms < state.scheduled_observation_ms
        {
            continue;
        }
        let scheduled_ms = state.scheduled_observation_ms;
        let latest = snapshots
            .iter()
            .filter(|snapshot| snapshot.sample_time_ms <= scheduled_ms)
            .max_by_key(|snapshot| snapshot.sample_time_ms);
        let Some(snapshot) = latest else {
            reject_after_grace(
                event,
                phase,
                now_ms,
                observation_grace_ms,
                "missing_causal_snapshot",
            );
            continue;
        };
        if scheduled_ms - snapshot.sample_time_ms > max_snapshot_age_ms {
            reject_after_grace(event, phase, now_ms, observation_grace_ms, "stale_snapshot");
            continue;
        }
        if snapshot.price_source != "AggTradeLast" {
            reject_after_grace(
                event,
                phase,
                now_ms,
                observation_grace_ms,
                "unsupported_price_source",
            );
            continue;
        }
        if !snapshot.high_confidence || !snapshot.execution_grade {
            reject_after_grace(
                event,
                phase,
                now_ms,
                observation_grace_ms,
                "snapshot_not_high_quality",
            );
            continue;
        }
        ensure!(
            snapshot.price.is_finite() && snapshot.price > 0.0,
            "PathRisk live snapshot price is invalid"
        );
        let distribution = predict(phase, &snapshot.feature_values)?;
        let state = event
            .phases
            .get_mut(&phase)
            .expect("PathRisk phase checked above");
        state.lifecycle = PathRiskLiveLifecycle::Predicted;
        state.prediction = Some(PathRiskRuntimePrediction {
            scheduled_observation_ms: scheduled_ms,
            predicted_at_ms: now_ms,
            snapshot_time_ms: snapshot.sample_time_ms,
            snapshot_age_ms: scheduled_ms - snapshot.sample_time_ms,
            observation_id: snapshot.observation_id.clone(),
            observation_price: snapshot.price,
            distribution,
            actionable: false,
        });
        added += 1;
    }
    Ok(added)
}

pub fn settle_path_risk_runtime_event(
    event: &mut PathRiskRuntimeEvent,
    rows: &[PathRiskDatasetRow],
) -> anyhow::Result<usize> {
    validate_runtime_event(event)?;
    let mut added = 0;
    for phase in PathRiskPhase::ALL {
        let state = event
            .phases
            .get(&phase)
            .with_context(|| format!("PathRisk runtime is missing phase {phase:?}"))?;
        let Some(prediction) = state.prediction.as_ref() else {
            continue;
        };
        if state.settlement.is_some() {
            continue;
        }
        let Some(row) = rows.iter().find(|row| {
            row.window_id == event.window_id
                && row.phase == phase
                && row.observation_id == prediction.observation_id
        }) else {
            continue;
        };
        ensure!(
            !row.actionable,
            "PathRisk actual row must be non-actionable"
        );
        let material = prediction.distribution.material_move_bps;
        let upper = prediction.distribution.upper_excursion.clone();
        let lower = prediction.distribution.lower_excursion.clone();
        let first_material_side = first_material_side(row, material);
        let state = event
            .phases
            .get_mut(&phase)
            .expect("PathRisk phase checked above");
        state.lifecycle = PathRiskLiveLifecycle::Settled;
        state.settlement = Some(PathRiskRuntimeSettlement {
            settled_at_ms: row.target_settlement_ms,
            max_up_bps: row.max_up_bps,
            max_down_bps: row.max_down_bps,
            max_up_offset_ms: row.max_up_offset_ms,
            max_down_offset_ms: row.max_down_offset_ms,
            first_material_side,
            upper_p50_covered: row.max_up_bps <= upper.p50,
            upper_p80_covered: row.max_up_bps <= upper.p80,
            upper_p95_covered: row.max_up_bps <= upper.p95,
            lower_p50_covered: row.max_down_bps <= lower.p50,
            lower_p80_covered: row.max_down_bps <= lower.p80,
            lower_p95_covered: row.max_down_bps <= lower.p95,
            actionable: false,
        });
        added += 1;
    }
    Ok(added)
}

fn reject_after_grace(
    event: &mut PathRiskRuntimeEvent,
    phase: PathRiskPhase,
    now_ms: i64,
    grace_ms: i64,
    reason: &str,
) {
    let state = event
        .phases
        .get_mut(&phase)
        .expect("PathRisk phase checked above");
    if now_ms > state.scheduled_observation_ms + grace_ms {
        state.lifecycle = PathRiskLiveLifecycle::NotEvaluable;
        state.reason = Some(reason.into());
    }
}

fn first_material_side(row: &PathRiskDatasetRow, material_move_bps: f64) -> String {
    for point in &row.path_points {
        if point.return_bps >= material_move_bps {
            return "upper".into();
        }
        if point.return_bps <= -material_move_bps {
            return "lower".into();
        }
    }
    "neither".into()
}

fn validate_runtime_event(event: &PathRiskRuntimeEvent) -> anyhow::Result<()> {
    ensure!(
        event.schema_version == PATH_RISK_RUNTIME_SCHEMA_VERSION && !event.actionable,
        "unsupported or actionable PathRisk runtime event"
    );
    ensure!(
        event.phases.values().all(|state| {
            !state.actionable
                && state
                    .prediction
                    .as_ref()
                    .is_none_or(|prediction| !prediction.actionable)
                && state
                    .settlement
                    .as_ref()
                    .is_none_or(|settlement| !settlement.actionable)
        }),
        "PathRisk runtime contains actionable output"
    );
    Ok(())
}

fn load_latest_path_risk_anchor(
    samples_path: &Path,
    now_ms: i64,
) -> anyhow::Result<Option<PathRiskLiveAnchor>> {
    let file = fs::File::open(samples_path)
        .with_context(|| format!("failed to open {}", samples_path.display()))?;
    let mut lines = BufReader::new(file).lines();
    let header = lines
        .next()
        .transpose()?
        .context("PathRisk samples CSV is empty")?;
    let indexes = csv_indexes(&header);
    for required in [
        "schema_version",
        "event_cluster_id",
        "sample_time",
        "window_start_time",
        "target_settlement_time",
    ] {
        ensure!(
            indexes.contains_key(required),
            "PathRisk samples CSV missing `{required}`"
        );
    }
    let mut anchors = BTreeMap::<String, PathRiskLiveAnchor>::new();
    for line in lines {
        let fields = split_csv_line(&line?);
        let field = |name: &str| csv_field(&fields, &indexes, name);
        if field("schema_version") != Some(TEN_MINUTE_SAMPLE_SCHEMA) {
            continue;
        }
        let (Some(window_id), Some(anchor_sample_time_ms), Some(window_start_ms), Some(target_ms)) = (
            field("event_cluster_id").filter(|value| !value.is_empty()),
            field("sample_time").and_then(parse_timestamp_ms),
            field("window_start_time").and_then(parse_timestamp_ms),
            field("target_settlement_time").and_then(parse_timestamp_ms),
        ) else {
            continue;
        };
        if target_ms != window_start_ms + 600_000
            || !(window_start_ms..=window_start_ms + 10_000).contains(&anchor_sample_time_ms)
            || window_start_ms > now_ms
            || now_ms > target_ms + 5_000
        {
            continue;
        }
        let anchor = PathRiskLiveAnchor {
            window_id: window_id.into(),
            anchor_sample_time_ms,
            window_start_ms,
            target_settlement_ms: target_ms,
        };
        anchors
            .entry(window_id.into())
            .and_modify(|existing| {
                if anchor.anchor_sample_time_ms < existing.anchor_sample_time_ms {
                    *existing = anchor.clone();
                }
            })
            .or_insert(anchor);
    }
    Ok(anchors
        .into_values()
        .max_by_key(|anchor| anchor.window_start_ms))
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

fn append_prediction_rows(
    output_dir: &Path,
    events: &[PathRiskRuntimeEvent],
) -> anyhow::Result<()> {
    let path = output_dir.join(PATH_RISK_PREDICTIONS_FILE);
    let existing = existing_keys(&path)?;
    let mut file = OpenOptions::new().append(true).open(&path)?;
    for event in events {
        for (phase, phase_state) in &event.phases {
            let key = format!("{},{}", event.window_id, phase_label(*phase));
            if existing.contains(&key) {
                continue;
            }
            let Some(prediction) = &phase_state.prediction else {
                continue;
            };
            writeln!(
                file,
                "{},{},{},{},{},{},{},{:.8},{},false",
                csv_quote(&event.window_id),
                phase_label(*phase),
                prediction.scheduled_observation_ms,
                prediction.predicted_at_ms,
                prediction.snapshot_time_ms,
                prediction.snapshot_age_ms,
                csv_quote(&prediction.observation_id),
                prediction.observation_price,
                csv_quote(&serde_json::to_string(&prediction.distribution)?),
            )?;
        }
    }
    file.sync_data()?;
    Ok(())
}

fn append_settlement_rows(
    output_dir: &Path,
    events: &[PathRiskRuntimeEvent],
) -> anyhow::Result<()> {
    let path = output_dir.join(PATH_RISK_SETTLEMENTS_FILE);
    let existing = existing_keys(&path)?;
    let mut file = OpenOptions::new().append(true).open(&path)?;
    for event in events {
        for (phase, phase_state) in &event.phases {
            let key = format!("{},{}", event.window_id, phase_label(*phase));
            if existing.contains(&key) {
                continue;
            }
            let Some(settlement) = &phase_state.settlement else {
                continue;
            };
            let coverage = serde_json::json!({
                "upper": [settlement.upper_p50_covered, settlement.upper_p80_covered, settlement.upper_p95_covered],
                "lower": [settlement.lower_p50_covered, settlement.lower_p80_covered, settlement.lower_p95_covered],
            });
            writeln!(
                file,
                "{},{},{},{:.8},{:.8},{},{},{},{},false",
                csv_quote(&event.window_id),
                phase_label(*phase),
                settlement.settled_at_ms,
                settlement.max_up_bps,
                settlement.max_down_bps,
                settlement.max_up_offset_ms,
                settlement.max_down_offset_ms,
                settlement.first_material_side,
                csv_quote(&coverage.to_string()),
            )?;
        }
    }
    file.sync_data()?;
    Ok(())
}

fn append_coverage_settlement_rows(
    output_dir: &Path,
    events: &[PathRiskRuntimeEvent],
) -> anyhow::Result<()> {
    let path = output_dir.join(PATH_RISK_COVERAGE_SETTLEMENTS_FILE);
    ensure_csv(&path, COVERAGE_SETTLEMENT_HEADER)?;
    let existing = existing_coverage_keys(&path)?;
    let mut file = OpenOptions::new().append(true).open(&path)?;
    for event in events {
        for (phase, phase_state) in &event.phases {
            let key = format!("{},{}", event.window_id, phase_label(*phase));
            if existing.contains(&key) {
                continue;
            }
            let (Some(prediction), Some(settlement)) =
                (&phase_state.prediction, &phase_state.settlement)
            else {
                continue;
            };
            let upper = &prediction.distribution.upper_excursion;
            let lower = &prediction.distribution.lower_excursion;
            let upper_breached = settlement.max_up_bps > upper.p80;
            let lower_breached = settlement.max_down_bps > lower.p80;
            let coverage_status = if upper_breached || lower_breached {
                "breached_p80"
            } else {
                "within_p80"
            };
            let breach_sides = match (upper_breached, lower_breached) {
                (false, false) => "none",
                (true, false) => "upper",
                (false, true) => "lower",
                (true, true) => "both",
            };
            let fields = vec![
                csv_quote(COVERAGE_SETTLEMENT_SCHEMA_VERSION),
                csv_quote(&event.window_id),
                phase_label(*phase).to_string(),
                csv_quote(&prediction.distribution.model_version),
                prediction.scheduled_observation_ms.to_string(),
                prediction.predicted_at_ms.to_string(),
                prediction.snapshot_time_ms.to_string(),
                prediction.snapshot_age_ms.to_string(),
                csv_quote(&prediction.observation_id),
                format!("{:.8}", prediction.observation_price),
                settlement.settled_at_ms.to_string(),
                format!("{:.8}", upper.p50),
                format!("{:.8}", upper.p80),
                format!("{:.8}", upper.p95),
                format!("{:.8}", lower.p50),
                format!("{:.8}", lower.p80),
                format!("{:.8}", lower.p95),
                format!("{:.8}", settlement.max_up_bps),
                format!("{:.8}", settlement.max_down_bps),
                settlement.max_up_offset_ms.to_string(),
                settlement.max_down_offset_ms.to_string(),
                csv_quote(&settlement.first_material_side),
                coverage_status.to_string(),
                breach_sides.to_string(),
                coverage_bucket(settlement.max_up_bps, upper.p50, upper.p80, upper.p95).into(),
                coverage_bucket(settlement.max_down_bps, lower.p50, lower.p80, lower.p95).into(),
                "coverage_not_accuracy".into(),
                "false".into(),
            ];
            writeln!(file, "{}", fields.join(","))?;
        }
    }
    file.sync_data()?;
    Ok(())
}

fn coverage_bucket(actual: f64, p50: f64, p80: f64, p95: f64) -> &'static str {
    if actual <= p50 {
        "within_p50"
    } else if actual <= p80 {
        "within_p80"
    } else if actual <= p95 {
        "within_p95"
    } else {
        "outside_p95"
    }
}

fn existing_coverage_keys(path: &Path) -> anyhow::Result<BTreeSet<String>> {
    let file = fs::File::open(path)?;
    let mut lines = BufReader::new(file).lines();
    let header = lines
        .next()
        .transpose()?
        .context("PathRisk coverage settlements CSV is empty")?;
    ensure!(
        header == COVERAGE_SETTLEMENT_HEADER,
        "PathRisk coverage settlements CSV header mismatch"
    );
    let indexes = csv_indexes(&header);
    let mut keys = BTreeSet::new();
    for line in lines {
        let fields = split_csv_line(&line?);
        let Some(window_id) = csv_field(&fields, &indexes, "window_id") else {
            continue;
        };
        let Some(phase) = csv_field(&fields, &indexes, "phase") else {
            continue;
        };
        keys.insert(format!("{window_id},{phase}"));
    }
    Ok(keys)
}

fn existing_keys(path: &Path) -> anyhow::Result<BTreeSet<String>> {
    let file = fs::File::open(path)?;
    let mut keys = BTreeSet::new();
    for line in BufReader::new(file).lines().skip(1) {
        let fields = split_csv_line(&line?);
        if fields.len() >= 2 {
            keys.insert(format!("{},{}", fields[0], fields[1]));
        }
    }
    Ok(keys)
}

fn initialize_csv(path: &Path, header: &str) -> anyhow::Result<()> {
    ensure!(
        !path.exists(),
        "PathRisk runtime CSV already exists: {}",
        path.display()
    );
    let mut file = OpenOptions::new().create_new(true).write(true).open(path)?;
    writeln!(file, "{header}")?;
    file.sync_all()?;
    Ok(())
}

fn ensure_csv(path: &Path, header: &str) -> anyhow::Result<()> {
    match OpenOptions::new().create_new(true).write(true).open(path) {
        Ok(mut file) => {
            writeln!(file, "{header}")?;
            file.sync_all()?;
            Ok(())
        }
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
            let existing = BufReader::new(fs::File::open(path)?)
                .lines()
                .next()
                .transpose()?
                .unwrap_or_default();
            ensure!(existing == header, "PathRisk runtime CSV header mismatch");
            Ok(())
        }
        Err(error) => Err(error.into()),
    }
}

fn phase_label(phase: PathRiskPhase) -> &'static str {
    match phase {
        PathRiskPhase::Seconds120 => "120",
        PathRiskPhase::Seconds180 => "180",
    }
}

fn identity_hash(identity: &PathRiskRuntimeIdentity) -> anyhow::Result<String> {
    let mut unsigned = identity.clone();
    unsigned.identity_sha256.clear();
    Ok(sha256_hex(&serde_json::to_vec(&unsigned)?))
}

fn load_json<T: for<'de> Deserialize<'de>>(path: &Path) -> anyhow::Result<T> {
    let bytes = fs::read(path).with_context(|| format!("failed to read {}", path.display()))?;
    serde_json::from_slice(&bytes).with_context(|| format!("invalid JSON {}", path.display()))
}

fn write_json_atomic<T: Serialize>(path: &Path, value: &T, replace: bool) -> anyhow::Result<()> {
    if !replace {
        ensure!(
            !path.exists(),
            "PathRisk output already exists: {}",
            path.display()
        );
    }
    trading_infra::storage::atomic_json::write_pretty(path, value)
}

fn write_bytes_atomic(path: &Path, bytes: &[u8], replace: bool) -> anyhow::Result<()> {
    if !replace {
        ensure!(
            !path.exists(),
            "PathRisk output already exists: {}",
            path.display()
        );
    }
    let temporary = path.with_extension(format!("tmp-{}", std::process::id()));
    let result = (|| {
        let mut file = OpenOptions::new()
            .create(true)
            .truncate(true)
            .write(true)
            .open(&temporary)?;
        file.write_all(bytes)?;
        file.sync_all()?;
        fs::rename(&temporary, path)?;
        anyhow::Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temporary);
    }
    result
}

fn csv_quote(value: &str) -> String {
    format!("\"{}\"", value.replace('"', "\"\""))
}

#[cfg(test)]
mod coverage_settlement_tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn coverage_settlement_v2_persists_frozen_prediction_and_realized_path() {
        let root =
            std::env::temp_dir().join(format!("path-risk-coverage-v2-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        let event = settled_event();

        append_coverage_settlement_rows(&root, std::slice::from_ref(&event)).unwrap();
        append_coverage_settlement_rows(&root, &[event]).unwrap();

        let text = fs::read_to_string(root.join(PATH_RISK_COVERAGE_SETTLEMENTS_FILE)).unwrap();
        let lines = text.lines().collect::<Vec<_>>();
        assert_eq!(lines.len(), 2, "{text}");
        let header = lines[0];
        for field in [
            "schema_version",
            "window_id",
            "phase",
            "model_version",
            "observation_price",
            "upper_p50_bps",
            "upper_p80_bps",
            "upper_p95_bps",
            "lower_p50_bps",
            "lower_p80_bps",
            "lower_p95_bps",
            "max_up_bps",
            "max_down_bps",
            "max_up_offset_ms",
            "max_down_offset_ms",
            "first_material_side",
            "p80_coverage_status",
            "p80_breach_sides",
            "upper_bucket",
            "lower_bucket",
            "interpretation",
            "actionable",
        ] {
            assert!(header.split(',').any(|candidate| candidate == field));
        }
        let row = lines[1];
        assert_eq!(
            split_csv_line(row).len(),
            header.split(',').count(),
            "misaligned coverage settlement row: {row}"
        );
        for expected in [
            "ten-minute-path-risk-coverage-settlement.v2",
            "window-coverage",
            "path-risk-test.v1",
            "65000.00000000",
            "4.20000000",
            "8.40000000",
            "13.00000000",
            "3.80000000",
            "7.90000000",
            "12.50000000",
            "8.00000000",
            "3.00000000",
            "upper",
            "within_p80",
            "none",
            "within_p50",
            "coverage_not_accuracy",
            "false",
        ] {
            assert!(row.contains(expected), "missing {expected}: {row}");
        }
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn coverage_settlement_v2_records_each_p80_breach_side() {
        let root = std::env::temp_dir().join(format!(
            "path-risk-coverage-v2-breaches-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        let cases = [
            ("within", 8.0, 3.0, "within_p80", "none"),
            ("upper", 9.0, 3.0, "breached_p80", "upper"),
            ("lower", 8.0, 8.0, "breached_p80", "lower"),
            ("both", 9.0, 8.0, "breached_p80", "both"),
        ];
        let events = cases
            .iter()
            .map(|(window, max_up, max_down, _, _)| {
                let mut event = settled_event();
                event.window_id = (*window).into();
                let settlement = event
                    .phases
                    .get_mut(&PathRiskPhase::Seconds120)
                    .and_then(|phase| phase.settlement.as_mut())
                    .unwrap();
                settlement.max_up_bps = *max_up;
                settlement.max_down_bps = *max_down;
                event
            })
            .collect::<Vec<_>>();

        append_coverage_settlement_rows(&root, &events).unwrap();

        let text = fs::read_to_string(root.join(PATH_RISK_COVERAGE_SETTLEMENTS_FILE)).unwrap();
        let mut lines = text.lines();
        let header = lines.next().unwrap();
        let indexes = csv_indexes(header);
        let rows = lines
            .map(|line| split_csv_line(line))
            .map(|fields| {
                (
                    csv_field(&fields, &indexes, "window_id")
                        .unwrap()
                        .to_string(),
                    (
                        csv_field(&fields, &indexes, "p80_coverage_status")
                            .unwrap()
                            .to_string(),
                        csv_field(&fields, &indexes, "p80_breach_sides")
                            .unwrap()
                            .to_string(),
                    ),
                )
            })
            .collect::<BTreeMap<_, _>>();
        for (window, _, _, status, sides) in cases {
            assert_eq!(
                rows.get(window),
                Some(&(status.to_string(), sides.to_string())),
                "{window}: {text}"
            );
        }
        fs::remove_dir_all(root).unwrap();
    }

    fn settled_event() -> PathRiskRuntimeEvent {
        let distribution: PathDistributionPrediction = serde_json::from_value(json!({
            "model_version": "path-risk-test.v1",
            "phase": "seconds120",
            "material_move_bps": 4.0,
            "upper_excursion": {"p50": 4.2, "p80": 8.4, "p95": 13.0},
            "lower_excursion": {"p50": 3.8, "p80": 7.9, "p95": 12.5},
            "upper_time": {"p50": 80000.0, "p80": 160000.0, "p95": 250000.0},
            "lower_time": {"p50": 90000.0, "p80": 170000.0, "p95": 260000.0},
            "upper_touch": {"barriers_bps": [4.0], "probabilities": [0.4]},
            "lower_touch": {"barriers_bps": [4.0], "probabilities": [0.35]},
            "first_upper_probability": 0.4,
            "first_lower_probability": 0.35,
            "neither_probability": 0.25,
            "actionable": false
        }))
        .unwrap();
        let phase = PathRiskRuntimePhaseState {
            phase: PathRiskPhase::Seconds120,
            lifecycle: PathRiskLiveLifecycle::Settled,
            scheduled_observation_ms: 2_000_000_120_000,
            prediction: Some(PathRiskRuntimePrediction {
                scheduled_observation_ms: 2_000_000_120_000,
                predicted_at_ms: 2_000_000_120_500,
                snapshot_time_ms: 2_000_000_119_900,
                snapshot_age_ms: 100,
                observation_id: "observation-120".into(),
                observation_price: 65_000.0,
                distribution,
                actionable: false,
            }),
            settlement: Some(PathRiskRuntimeSettlement {
                settled_at_ms: 2_000_000_600_000,
                max_up_bps: 8.0,
                max_down_bps: 3.0,
                max_up_offset_ms: 70_000,
                max_down_offset_ms: 140_000,
                first_material_side: "upper".into(),
                upper_p50_covered: false,
                upper_p80_covered: true,
                upper_p95_covered: true,
                lower_p50_covered: true,
                lower_p80_covered: true,
                lower_p95_covered: true,
                actionable: false,
            }),
            reason: None,
            actionable: false,
        };
        PathRiskRuntimeEvent {
            schema_version: PATH_RISK_RUNTIME_SCHEMA_VERSION.into(),
            window_id: "window-coverage".into(),
            anchor_sample_time_ms: 2_000_000_000_500,
            window_start_ms: 2_000_000_000_000,
            target_settlement_ms: 2_000_000_600_000,
            phases: BTreeMap::from([(PathRiskPhase::Seconds120, phase)]),
            actionable: false,
        }
    }
}

struct RuntimeLock {
    path: PathBuf,
}

impl RuntimeLock {
    fn acquire(path: &Path) -> anyhow::Result<Self> {
        for attempt in 0..2 {
            match OpenOptions::new().create_new(true).write(true).open(path) {
                Ok(mut file) => {
                    writeln!(file, "{}", std::process::id())?;
                    file.sync_all()?;
                    return Ok(Self {
                        path: path.to_path_buf(),
                    });
                }
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists && attempt == 0 => {
                    let owner = fs::read_to_string(path)
                        .ok()
                        .and_then(|value| value.trim().parse::<u32>().ok());
                    if owner.is_some_and(process_is_alive) {
                        anyhow::bail!(
                            "PathRisk runtime update is already running: {}",
                            path.display()
                        );
                    }
                    fs::remove_file(path).with_context(|| {
                        format!("failed to recover stale PathRisk lock {}", path.display())
                    })?;
                }
                Err(error) => {
                    return Err(error).with_context(|| {
                        format!(
                            "PathRisk runtime update is already running: {}",
                            path.display()
                        )
                    });
                }
            }
        }
        unreachable!("PathRisk runtime lock acquisition attempts are bounded")
    }
}

impl Drop for RuntimeLock {
    fn drop(&mut self) {
        let owns_lock = fs::read_to_string(&self.path)
            .ok()
            .and_then(|value| value.trim().parse::<u32>().ok())
            == Some(std::process::id());
        if owns_lock {
            let _ = fs::remove_file(&self.path);
        }
    }
}

#[cfg(unix)]
fn process_is_alive(pid: u32) -> bool {
    unsafe extern "C" {
        fn kill(pid: i32, signal: i32) -> i32;
    }
    if pid > i32::MAX as u32 {
        return false;
    }
    let result = unsafe { kill(pid as i32, 0) };
    result == 0 || std::io::Error::last_os_error().raw_os_error() == Some(1)
}

#[cfg(not(unix))]
fn process_is_alive(_pid: u32) -> bool {
    false
}

#[cfg(test)]
mod lock_tests {
    use super::RuntimeLock;
    use std::{fs, path::PathBuf};

    #[test]
    fn stale_owner_is_recovered_but_live_owner_is_not_stolen() {
        let root = std::env::temp_dir().join(format!(
            "path-risk-lock-{}-{}",
            std::process::id(),
            std::thread::current().name().unwrap_or("test")
        ));
        let path: PathBuf = root.join("runtime.lock");
        fs::create_dir_all(&root).unwrap();
        fs::write(&path, "999999999\n").unwrap();
        let recovered = RuntimeLock::acquire(&path).expect("recover stale lock");
        assert_eq!(
            fs::read_to_string(&path).unwrap().trim(),
            std::process::id().to_string()
        );
        drop(recovered);
        assert!(!path.exists());

        fs::write(&path, format!("{}\n", std::process::id())).unwrap();
        assert!(RuntimeLock::acquire(&path).is_err());
        fs::remove_file(&path).unwrap();
        fs::remove_dir_all(root).unwrap();
    }
}
