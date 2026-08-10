use anyhow::ensure;

use crate::config::{CrowdEntryForecastConfig, CrowdEntryJointPathMode};
use crate::crowd_entry::{
    advice::EventContractDirection,
    conflict_review::{
        ConflictDecisionConfigV1, OppositeEpisodeConfigV1, OppositeEpisodeDetector,
        OppositeEvidenceV1, PairedMonteCarloComparisonV1, decide_review, review_pair,
    },
    dual_shadow::{
        DualShadowEngine, DualShadowObservationV1, DualShadowStateV1, DualShadowUpdateV1,
        ShadowModelEvaluationV1, ShadowModelKindV1,
    },
    dual_shadow_recorder::DualShadowEvaluationRecordV1,
    forecast::ForecastDirection,
    joint_path_model::{
        CrowdEntryJointPathArtifactV1, JointPathCalibrationStateV1, apply_joint_path_calibration,
    },
    joint_path_monte_carlo::{JointPathEstimateV1, JointPathReadinessV1},
    monte_carlo::{MonteCarloEstimateV1, MonteCarloReadiness, MonteCarloSimulationConfig},
    monte_carlo_input::MonteCarloInputV1,
    path_monte_carlo::CrowdPathContextV1,
    path_monte_carlo::CrowdPathEstimateV1,
    probability::CrowdProbabilitiesV1,
    signal_lifecycle::{
        CandidateStateV1, LifecycleStateV1, LifecycleUpdate, ProbabilityObservationV1,
        SignalLifecycleConfigV1, SignalLifecycleEngine,
    },
};
use crate::liquidity::microstructure::DepthBehaviorSnapshotV1;

pub fn validate_dual_shadow_sampling_config(
    config: &CrowdEntryForecastConfig,
) -> anyhow::Result<()> {
    config.validate_probability_boundaries()?;
    if !config.dual_shadow_sampling_enabled {
        return Ok(());
    }
    ensure!(
        config.joint_path_mode == CrowdEntryJointPathMode::Shadow,
        "dual-shadow sampling requires joint_path_mode=shadow"
    );
    ensure!(
        !config.allow_paper && !config.allow_live,
        "dual-shadow sampling is research-only; Paper/Live must remain false"
    );
    Ok(())
}

#[derive(Debug, Clone, PartialEq)]
pub struct DualShadowRuntimeModelInputV1 {
    pub model: ShadowModelKindV1,
    pub raw_p_up: Option<f64>,
    pub calibrated_p_up: Option<f64>,
    pub blockers: Vec<String>,
    pub artifact_id: Option<String>,
    pub artifact_state: Option<JointPathCalibrationStateV1>,
    pub evaluation_latency_ms: u64,
}

impl DualShadowRuntimeModelInputV1 {
    pub fn ready(
        model: ShadowModelKindV1,
        raw_p_up: f64,
        calibrated_p_up: Option<f64>,
        artifact_id: Option<String>,
        artifact_state: Option<JointPathCalibrationStateV1>,
        evaluation_latency_ms: u64,
    ) -> Self {
        Self {
            model,
            raw_p_up: Some(raw_p_up),
            calibrated_p_up,
            blockers: Vec::new(),
            artifact_id,
            artifact_state,
            evaluation_latency_ms,
        }
    }

    pub fn not_ready(
        model: ShadowModelKindV1,
        blockers: Vec<String>,
        artifact_id: Option<String>,
        artifact_state: Option<JointPathCalibrationStateV1>,
        evaluation_latency_ms: u64,
    ) -> Self {
        Self {
            model,
            raw_p_up: None,
            calibrated_p_up: None,
            blockers,
            artifact_id,
            artifact_state,
            evaluation_latency_ms,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct DualShadowRuntimeFrameV1 {
    pub candidate: crate::crowd_entry::dual_shadow::DualShadowCandidateV1,
    pub v5: DualShadowRuntimeModelInputV1,
    pub v6: DualShadowRuntimeModelInputV1,
    pub session: String,
    pub volatility_bucket: String,
    pub data_quality: f64,
    pub depth_behavior: Option<DepthBehaviorSnapshotV1>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct DualShadowRuntimeUpdateV1 {
    pub state_update: DualShadowUpdateV1,
    pub evaluations: Vec<DualShadowEvaluationRecordV1>,
}

#[derive(Debug, Clone)]
pub struct DualShadowRuntimeControllerV1 {
    enabled: bool,
    min_data_quality: f64,
    max_evaluation_latency_ms: u64,
    engine: DualShadowEngine,
}

impl DualShadowRuntimeControllerV1 {
    pub fn new(
        config: &CrowdEntryForecastConfig,
        state: Option<DualShadowStateV1>,
    ) -> anyhow::Result<Self> {
        validate_dual_shadow_sampling_config(config)?;
        let engine = state
            .map(DualShadowEngine::from_state)
            .transpose()?
            .unwrap_or_default();
        Ok(Self {
            enabled: config.dual_shadow_sampling_enabled,
            min_data_quality: config.dual_shadow_min_data_quality,
            max_evaluation_latency_ms: config.dual_shadow_max_evaluation_latency_ms,
            engine,
        })
    }

    pub fn state(&self) -> &DualShadowStateV1 {
        self.engine.state()
    }

    pub fn observe(
        &mut self,
        frame: DualShadowRuntimeFrameV1,
    ) -> anyhow::Result<DualShadowRuntimeUpdateV1> {
        ensure!(self.enabled, "dual-shadow sampling is disabled");
        ensure!(
            frame.v5.model == ShadowModelKindV1::V5 && frame.v6.model == ShadowModelKindV1::V6,
            "dual-shadow runtime model inputs are mislabelled"
        );
        ensure!(
            frame.data_quality.is_finite() && (0.0..=1.0).contains(&frame.data_quality),
            "dual-shadow runtime data quality is invalid"
        );
        ensure!(
            !frame.session.trim().is_empty() && !frame.volatility_bucket.trim().is_empty(),
            "dual-shadow runtime regime labels are empty"
        );
        let v5 = self.model_evaluation(&frame, &frame.v5)?;
        let v6 = self.model_evaluation(&frame, &frame.v6)?;
        let state_update = self.engine.observe(DualShadowObservationV1 {
            candidate: frame.candidate.clone(),
            v5,
            v6,
        })?;
        let opportunity_id = self
            .engine
            .state()
            .opportunity
            .as_ref()
            .map(|opportunity| opportunity.opportunity_id.clone())
            .unwrap_or_default();
        let evaluations = [&frame.v5, &frame.v6]
            .into_iter()
            .map(|model| {
                let mut blockers = model.blockers.clone();
                self.apply_runtime_blockers(&frame, model, &mut blockers);
                DualShadowEvaluationRecordV1 {
                    evaluation_id: format!(
                        "dual-shadow-evaluation:{}:{:?}:{}",
                        frame.candidate.episode_id, model.model, frame.candidate.observed_at_ms
                    )
                    .to_ascii_lowercase(),
                    opportunity_id: opportunity_id.clone(),
                    episode_id: frame.candidate.episode_id.clone(),
                    model: model.model,
                    observed_at_ms: frame.candidate.observed_at_ms,
                    readiness: if blockers.is_empty() {
                        "ready".to_owned()
                    } else {
                        "not_ready".to_owned()
                    },
                    blockers,
                    artifact_id: model.artifact_id.clone(),
                    artifact_state: model.artifact_state,
                    raw_p_up: model.raw_p_up,
                    calibrated_p_up: model.calibrated_p_up,
                    evaluation_latency_ms: model.evaluation_latency_ms,
                    session: frame.session.clone(),
                    volatility_bucket: frame.volatility_bucket.clone(),
                    data_quality: frame.data_quality,
                    depth_behavior: frame.depth_behavior.clone(),
                }
            })
            .collect();
        Ok(DualShadowRuntimeUpdateV1 {
            state_update,
            evaluations,
        })
    }

    fn model_evaluation(
        &self,
        frame: &DualShadowRuntimeFrameV1,
        model: &DualShadowRuntimeModelInputV1,
    ) -> anyhow::Result<ShadowModelEvaluationV1> {
        let mut blockers = model.blockers.clone();
        self.apply_runtime_blockers(frame, model, &mut blockers);
        if !blockers.is_empty() {
            return Ok(ShadowModelEvaluationV1::not_ready(
                model.model,
                frame.candidate.observed_at_ms,
                blockers,
            ));
        }
        let raw_p_up = model.raw_p_up.ok_or_else(|| {
            anyhow::anyhow!("ready dual-shadow runtime model has no raw probability")
        })?;
        let selected = model.calibrated_p_up.unwrap_or(raw_p_up);
        ensure!(
            raw_p_up.is_finite()
                && (0.0..=1.0).contains(&raw_p_up)
                && selected.is_finite()
                && (0.0..=1.0).contains(&selected),
            "dual-shadow runtime probability is invalid"
        );
        Ok(ShadowModelEvaluationV1::ready(
            model.model,
            frame.candidate.observed_at_ms,
            selected,
        ))
    }

    fn apply_runtime_blockers(
        &self,
        frame: &DualShadowRuntimeFrameV1,
        model: &DualShadowRuntimeModelInputV1,
        blockers: &mut Vec<String>,
    ) {
        if frame.data_quality < self.min_data_quality {
            blockers.push(format!(
                "data_quality {:.3} below {:.3}",
                frame.data_quality, self.min_data_quality
            ));
        }
        if model.evaluation_latency_ms > self.max_evaluation_latency_ms {
            blockers.push(format!(
                "evaluation_latency_ms {} exceeds {}",
                model.evaluation_latency_ms, self.max_evaluation_latency_ms
            ));
        }
        if model.raw_p_up.is_none() && blockers.is_empty() {
            blockers.push("raw probability is unavailable".to_owned());
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct JointPathLegacyGateSnapshotV1 {
    pub market_transmission: bool,
    pub probability_gap: f64,
    pub conservative_probability: f64,
    pub batch_direction_agreement: f64,
}

#[derive(Debug, Clone)]
pub struct JointPathRuntimeInputV1 {
    pub candidate_id: String,
    pub observed_at_ms: i64,
    pub entry_price: f64,
    pub estimate: JointPathEstimateV1,
    pub input_fresh: bool,
    pub frame_valid: bool,
    pub legacy_gates: JointPathLegacyGateSnapshotV1,
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct JointPathProbabilitySnapshotV1 {
    pub artifact_id: String,
    pub artifact_cutoff_ms: i64,
    pub raw_p_up: f64,
    pub raw_p_down: f64,
    pub calibrated_p_up: Option<f64>,
    pub calibrated_p_down: Option<f64>,
    pub seed: u64,
    pub requested_paths: usize,
    pub valid_paths: usize,
    pub effective_neighbor_count: f64,
    pub evaluation_latency_ms: u64,
    #[serde(default)]
    pub crowd_path: Option<CrowdPathEstimateV1>,
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct JointPathFrozenSignalV1 {
    pub protocol_version: String,
    pub signal_id: String,
    pub candidate_id: String,
    pub recommended_direction: EventContractDirection,
    pub signal_ts_ms: i64,
    pub target_ts_ms: i64,
    pub entry_price: f64,
    pub artifact_id: String,
    pub artifact_cutoff_ms: i64,
    pub oos_validation_state: JointPathCalibrationStateV1,
    pub raw_p_up: f64,
    pub raw_p_down: f64,
    pub calibrated_p_up: f64,
    pub calibrated_p_down: f64,
    pub seed: u64,
    pub requested_paths: usize,
    pub valid_paths: usize,
    pub effective_neighbor_count: f64,
    pub evaluation_latency_ms: u64,
    #[serde(default)]
    pub crowd_path: Option<CrowdPathEstimateV1>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum JointPathRuntimeUpdateV1 {
    Off,
    NotReady(Vec<String>),
    Shadow(JointPathProbabilitySnapshotV1),
    PendingTie(JointPathProbabilitySnapshotV1),
    FormalFrozen(JointPathFrozenSignalV1),
    AlreadyFrozen(JointPathFrozenSignalV1),
}

#[derive(Debug, Clone)]
pub struct JointPathRuntimeControllerV1 {
    mode: CrowdEntryJointPathMode,
    artifact: Option<CrowdEntryJointPathArtifactV1>,
    frozen: Option<JointPathFrozenSignalV1>,
    pending_tie: Option<(JointPathProbabilitySnapshotV1, i64)>,
}

impl JointPathRuntimeControllerV1 {
    pub fn new(
        mode: CrowdEntryJointPathMode,
        artifact: Option<CrowdEntryJointPathArtifactV1>,
        now_ms: i64,
    ) -> anyhow::Result<Self> {
        match mode {
            CrowdEntryJointPathMode::Off => {}
            CrowdEntryJointPathMode::Shadow => {
                if let Some(artifact) = artifact.as_ref() {
                    artifact.validate_structure()?;
                }
            }
            CrowdEntryJointPathMode::Formal => {
                artifact
                    .as_ref()
                    .ok_or_else(|| anyhow::anyhow!("formal joint-path artifact is missing"))?
                    .validate_for_runtime(now_ms)?;
            }
        }
        Ok(Self {
            mode,
            artifact,
            frozen: None,
            pending_tie: None,
        })
    }

    pub fn frozen_signal(&self) -> Option<&JointPathFrozenSignalV1> {
        self.frozen.as_ref()
    }

    pub fn artifact(&self) -> Option<&CrowdEntryJointPathArtifactV1> {
        self.artifact.as_ref()
    }

    pub fn formal_evaluation_complete(&self) -> bool {
        self.mode == CrowdEntryJointPathMode::Formal
            && (self.frozen.is_some() || self.pending_tie.is_some())
    }

    pub fn release_pending_tie_if_due(&mut self, observed_at_ms: i64) -> bool {
        if self
            .pending_tie
            .as_ref()
            .is_some_and(|(_, target_ts_ms)| observed_at_ms >= *target_ts_ms)
        {
            self.pending_tie = None;
            true
        } else {
            false
        }
    }

    pub fn restore_frozen(&mut self, signal: JointPathFrozenSignalV1) -> anyhow::Result<()> {
        ensure!(
            self.mode == CrowdEntryJointPathMode::Formal,
            "only formal joint-path mode may restore a frozen signal"
        );
        let artifact = self
            .artifact
            .as_ref()
            .ok_or_else(|| anyhow::anyhow!("cannot restore joint-path freeze without artifact"))?;
        ensure!(
            signal.protocol_version == artifact.protocol_version
                && signal.artifact_id == artifact.artifact_id
                && signal.artifact_cutoff_ms == artifact.training_cutoff_ms,
            "restored joint-path freeze does not match the active artifact"
        );
        ensure!(
            signal.oos_validation_state == JointPathCalibrationStateV1::Accepted,
            "restored joint-path freeze is not OOS accepted"
        );
        ensure!(
            signal.target_ts_ms == signal.signal_ts_ms.saturating_add(600_000),
            "restored joint-path freeze target is not T0+600 seconds"
        );
        signal
            .crowd_path
            .as_ref()
            .ok_or_else(|| anyhow::anyhow!("restored joint-path freeze is missing crowd path"))?
            .validate()?;
        if let Some(existing) = self.frozen.as_ref() {
            ensure!(
                existing == &signal,
                "cannot replace an existing joint-path freeze"
            );
        } else {
            self.frozen = Some(signal);
        }
        self.pending_tie = None;
        Ok(())
    }

    pub fn acknowledge_settlement(&mut self, signal_id: &str) -> anyhow::Result<()> {
        let frozen = self
            .frozen
            .as_ref()
            .ok_or_else(|| anyhow::anyhow!("no joint-path freeze is awaiting settlement"))?;
        ensure!(
            frozen.signal_id == signal_id,
            "joint-path settlement identity does not match the frozen signal"
        );
        self.frozen = None;
        Ok(())
    }

    pub fn observe(
        &mut self,
        input: JointPathRuntimeInputV1,
    ) -> anyhow::Result<JointPathRuntimeUpdateV1> {
        validate_joint_path_runtime_input(&input)?;
        if let Some(frozen) = self.frozen.as_ref() {
            return Ok(JointPathRuntimeUpdateV1::AlreadyFrozen(frozen.clone()));
        }
        if let Some((snapshot, _)) = self.pending_tie.as_ref() {
            return Ok(JointPathRuntimeUpdateV1::PendingTie(snapshot.clone()));
        }
        if self.mode == CrowdEntryJointPathMode::Off {
            return Ok(JointPathRuntimeUpdateV1::Off);
        }
        let Some(artifact) = self.artifact.as_ref() else {
            return Ok(JointPathRuntimeUpdateV1::NotReady(vec![
                "joint-path artifact is unavailable".to_owned(),
            ]));
        };
        let mut blockers = Vec::new();
        if !input.input_fresh {
            blockers.push("joint-path input is stale".to_owned());
        }
        if !input.frame_valid {
            blockers.push("joint-path frame is invalid".to_owned());
        }
        if input.estimate.readiness != JointPathReadinessV1::Ready {
            blockers.push(format!(
                "joint-path estimate is not ready: {:?}",
                input.estimate.readiness
            ));
        }
        if input.estimate.valid_paths < artifact.min_valid_paths {
            blockers.push(format!(
                "valid paths {}/{}",
                input.estimate.valid_paths, artifact.min_valid_paths
            ));
        }
        if input.estimate.effective_neighbor_count < artifact.min_effective_neighbors {
            blockers.push(format!(
                "effective neighbors {:.3}/{:.3}",
                input.estimate.effective_neighbor_count, artifact.min_effective_neighbors
            ));
        }
        if let Some(crowd_path) = input.estimate.crowd_path.as_ref() {
            crowd_path.validate()?;
            if self.mode == CrowdEntryJointPathMode::Formal {
                if crowd_path.path_count != input.estimate.valid_paths {
                    blockers.push(format!(
                        "crowd path count {} does not reconcile with {} valid paths",
                        crowd_path.path_count, input.estimate.valid_paths
                    ));
                }
                let Some(joint) = crowd_path.joint_v2.as_ref() else {
                    blockers.push("formal crowd path is missing the joint partition".to_owned());
                    return Ok(JointPathRuntimeUpdateV1::NotReady(blockers));
                };
                if joint.p_unresolved > 1e-9 {
                    blockers.push(format!(
                        "crowd path unresolved mass {:.6} does not reconcile with terminal paths",
                        joint.p_unresolved
                    ));
                }
                if let Some(raw_p_up) = input.estimate.raw_p_up {
                    let path_p_up = match crowd_path.primary_direction {
                        ForecastDirection::Long => joint.p_follow + 0.5 * joint.p_flat,
                        ForecastDirection::Short => joint.p_opposite + 0.5 * joint.p_flat,
                    };
                    if (path_p_up - raw_p_up).abs() > 1e-9 {
                        blockers.push(format!(
                            "crowd path UP {:.6} does not reconcile with raw UP {:.6}",
                            path_p_up, raw_p_up
                        ));
                    }
                }
            }
        } else if self.mode == CrowdEntryJointPathMode::Formal {
            blockers.push("formal joint-path estimate is missing crowd path partition".to_owned());
        }
        if !blockers.is_empty() {
            return Ok(JointPathRuntimeUpdateV1::NotReady(blockers));
        }
        let raw_p_up = input
            .estimate
            .raw_p_up
            .ok_or_else(|| anyhow::anyhow!("ready joint-path estimate is missing raw UP"))?;
        let raw_p_down = input
            .estimate
            .raw_p_down
            .ok_or_else(|| anyhow::anyhow!("ready joint-path estimate is missing raw DOWN"))?;
        ensure!(
            (raw_p_up + raw_p_down - 1.0).abs() <= 1e-9,
            "joint-path raw probabilities must sum to one"
        );
        let calibrated_p_up = if artifact.calibration.state == JointPathCalibrationStateV1::Accepted
        {
            Some(apply_joint_path_calibration(
                raw_p_up,
                &artifact.calibration,
            )?)
        } else {
            None
        };
        let calibrated_p_down = calibrated_p_up.map(|value| 1.0 - value);
        let snapshot = JointPathProbabilitySnapshotV1 {
            artifact_id: artifact.artifact_id.clone(),
            artifact_cutoff_ms: artifact.training_cutoff_ms,
            raw_p_up,
            raw_p_down,
            calibrated_p_up,
            calibrated_p_down,
            seed: input.estimate.seed,
            requested_paths: input.estimate.requested_paths,
            valid_paths: input.estimate.valid_paths,
            effective_neighbor_count: input.estimate.effective_neighbor_count,
            evaluation_latency_ms: input.estimate.elapsed_ms,
            crowd_path: input.estimate.crowd_path.clone(),
        };
        if self.mode == CrowdEntryJointPathMode::Shadow {
            return Ok(JointPathRuntimeUpdateV1::Shadow(snapshot));
        }
        let calibrated_p_up = snapshot
            .calibrated_p_up
            .ok_or_else(|| anyhow::anyhow!("formal joint-path calibration is unavailable"))?;
        if (calibrated_p_up - 0.5).abs() <= f64::EPSILON {
            self.pending_tie = Some((
                snapshot.clone(),
                input.observed_at_ms.saturating_add(600_000),
            ));
            return Ok(JointPathRuntimeUpdateV1::PendingTie(snapshot));
        }
        let signal_ts_ms = input.observed_at_ms;
        let target_ts_ms = signal_ts_ms
            .checked_add(600_000)
            .ok_or_else(|| anyhow::anyhow!("joint-path target timestamp overflow"))?;
        let recommended_direction = if calibrated_p_up > 0.5 {
            EventContractDirection::Up
        } else {
            EventContractDirection::Down
        };
        let signal = JointPathFrozenSignalV1 {
            protocol_version: artifact.protocol_version.clone(),
            signal_id: format!("crowd-entry-joint-path-formal:v6:{signal_ts_ms}:{target_ts_ms}"),
            candidate_id: input.candidate_id,
            recommended_direction,
            signal_ts_ms,
            target_ts_ms,
            entry_price: input.entry_price,
            artifact_id: snapshot.artifact_id,
            artifact_cutoff_ms: snapshot.artifact_cutoff_ms,
            oos_validation_state: artifact.calibration.state,
            raw_p_up,
            raw_p_down,
            calibrated_p_up,
            calibrated_p_down: 1.0 - calibrated_p_up,
            seed: snapshot.seed,
            requested_paths: snapshot.requested_paths,
            valid_paths: snapshot.valid_paths,
            effective_neighbor_count: snapshot.effective_neighbor_count,
            evaluation_latency_ms: snapshot.evaluation_latency_ms,
            crowd_path: snapshot.crowd_path,
        };
        self.frozen = Some(signal.clone());
        Ok(JointPathRuntimeUpdateV1::FormalFrozen(signal))
    }
}

fn validate_joint_path_runtime_input(input: &JointPathRuntimeInputV1) -> anyhow::Result<()> {
    ensure!(
        !input.candidate_id.trim().is_empty(),
        "joint-path candidate ID is empty"
    );
    ensure!(
        input.observed_at_ms >= 0,
        "joint-path observation timestamp is negative"
    );
    ensure!(
        input.entry_price.is_finite() && input.entry_price > 0.0,
        "joint-path entry price is invalid"
    );
    Ok(())
}

pub fn joint_path_runtime_seed(
    protocol: &str,
    artifact_id: &str,
    candidate_id: &str,
    evaluation_ts_ms: i64,
) -> u64 {
    let mut hash = 0xcbf29ce484222325_u64;
    for part in [protocol, artifact_id, candidate_id] {
        for byte in part.as_bytes().iter().chain(std::iter::once(&0xff)) {
            hash ^= u64::from(*byte);
            hash = hash.wrapping_mul(0x100000001b3);
        }
    }
    for byte in evaluation_ts_ms.to_le_bytes() {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(0x100000001b3);
    }
    hash.max(1)
}

#[derive(Debug, Clone, Copy)]
pub struct ProbabilityRuntimeConfigV1 {
    pub lifecycle: SignalLifecycleConfigV1,
    pub opposite_episode: OppositeEpisodeConfigV1,
    pub conflict_decision: ConflictDecisionConfigV1,
    pub simulation: MonteCarloSimulationConfig,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct RawOppositeEvidenceV1 {
    pub aggressive_flow_reversed: bool,
    pub cvd_reversed_or_collapsed: bool,
    pub zone_reclaimed_or_lost: bool,
    pub depth_absorption_or_migration: bool,
    pub oi_price_support: bool,
    pub original_transmission_failed: bool,
}

#[derive(Debug, Clone)]
pub struct ProbabilityRuntimeInputV1 {
    pub observation_id: String,
    pub observed_at_ms: i64,
    pub entry_price: f64,
    pub estimate: MonteCarloEstimateV1,
    pub monte_carlo_input: MonteCarloInputV1,
    pub path_context: CrowdPathContextV1,
    pub market_transmission: bool,
    pub structure_valid: bool,
    pub raw_opposite_evidence: RawOppositeEvidenceV1,
}

#[derive(Debug, Clone, PartialEq)]
pub enum RuntimeProbabilityUpdate {
    NotReady(Vec<String>),
    Lifecycle(LifecycleUpdate),
    PairedReview {
        comparison: Box<PairedMonteCarloComparisonV1>,
        lifecycle: LifecycleUpdate,
    },
}

#[derive(Debug, Clone)]
struct CandidateSimulationSnapshotV1 {
    input: MonteCarloInputV1,
    path_context: CrowdPathContextV1,
    observation: ProbabilityObservationV1,
}

#[derive(Debug, Clone)]
pub struct ProbabilityRuntimeController {
    config: ProbabilityRuntimeConfigV1,
    lifecycle: SignalLifecycleEngine,
    opposite_detector: OppositeEpisodeDetector,
    candidate_snapshot: Option<CandidateSimulationSnapshotV1>,
    candidate_snapshot_needs_rehydration: bool,
}

impl ProbabilityRuntimeController {
    pub fn new(config: ProbabilityRuntimeConfigV1) -> anyhow::Result<Self> {
        Ok(Self {
            lifecycle: SignalLifecycleEngine::new(config.lifecycle)?,
            opposite_detector: OppositeEpisodeDetector::new(config.opposite_episode)?,
            config,
            candidate_snapshot: None,
            candidate_snapshot_needs_rehydration: false,
        })
    }

    pub fn from_state(
        config: ProbabilityRuntimeConfigV1,
        state: LifecycleStateV1,
    ) -> anyhow::Result<Self> {
        let candidate_snapshot_needs_rehydration = matches!(
            &state,
            LifecycleStateV1::Candidate(_)
                | LifecycleStateV1::DataHold(_)
                | LifecycleStateV1::FormalFrozen(_)
        );
        Ok(Self {
            lifecycle: SignalLifecycleEngine::from_state(config.lifecycle, state)?,
            opposite_detector: OppositeEpisodeDetector::new(config.opposite_episode)?,
            config,
            candidate_snapshot: None,
            candidate_snapshot_needs_rehydration,
        })
    }

    pub fn lifecycle(&self) -> &SignalLifecycleEngine {
        &self.lifecycle
    }

    pub fn simulation_seed(&self, fallback_observation_id: &str) -> u64 {
        let episode_observation_id = match self.lifecycle.state() {
            LifecycleStateV1::Candidate(candidate) => candidate.initial.observation_id.as_str(),
            LifecycleStateV1::ConflictReview(review) => {
                review.candidate.initial.observation_id.as_str()
            }
            LifecycleStateV1::DataHold(held) => held.candidate.initial.observation_id.as_str(),
            LifecycleStateV1::FormalFrozen(signal) => signal.probabilities.observation_id.as_str(),
            LifecycleStateV1::Idle
            | LifecycleStateV1::Cancelled(_)
            | LifecycleStateV1::Settled(_) => fallback_observation_id,
        };
        stable_seed(episode_observation_id)
    }

    pub fn settle(
        &mut self,
        settlement_id: impl Into<String>,
    ) -> anyhow::Result<RuntimeProbabilityUpdate> {
        let update = self.lifecycle.settle(settlement_id)?;
        self.candidate_snapshot = None;
        self.candidate_snapshot_needs_rehydration = false;
        Ok(RuntimeProbabilityUpdate::Lifecycle(update))
    }

    pub fn handoff_to_settlement(
        &mut self,
        observed_at_ms: i64,
    ) -> anyhow::Result<RuntimeProbabilityUpdate> {
        let update = self.lifecycle.handoff_to_settlement(observed_at_ms)?;
        self.candidate_snapshot = None;
        self.candidate_snapshot_needs_rehydration = false;
        Ok(RuntimeProbabilityUpdate::Lifecycle(update))
    }

    pub fn observe(
        &mut self,
        input: ProbabilityRuntimeInputV1,
    ) -> anyhow::Result<RuntimeProbabilityUpdate> {
        ensure!(
            input.observed_at_ms == input.monte_carlo_input.observed_at_ms,
            "runtime probability timestamp differs from Monte Carlo input"
        );
        if input.estimate.readiness == MonteCarloReadiness::NotReady {
            ensure!(
                !input.estimate.blockers.is_empty(),
                "NOT_READY runtime estimate requires blockers"
            );
            return Ok(RuntimeProbabilityUpdate::NotReady(
                input.estimate.blockers.clone(),
            ));
        }
        let crowd_probabilities = CrowdProbabilitiesV1::from_monte_carlo(&input.estimate)?;
        let mut observation = ProbabilityObservationV1 {
            observation_id: input.observation_id.clone(),
            observed_at_ms: input.observed_at_ms,
            entry_price: input.entry_price,
            crowd_probabilities,
            p_up: required(input.estimate.p_up, "p_up")?,
            p_down: required(input.estimate.p_down, "p_down")?,
            p_up_conservative: required(input.estimate.p_up_conservative, "p_up_conservative")?,
            p_down_conservative: required(
                input.estimate.p_down_conservative,
                "p_down_conservative",
            )?,
            p_up_batch_agreement: required(
                input.estimate.p_up_batch_agreement,
                "p_up_batch_agreement",
            )?,
            p_down_batch_agreement: required(
                input.estimate.p_down_batch_agreement,
                "p_down_batch_agreement",
            )?,
            market_transmission: input.market_transmission,
            data_ready: true,
            structure_valid: input.structure_valid,
            opposite_event_id: None,
        };

        if self.candidate_snapshot_needs_rehydration {
            self.candidate_snapshot = Some(CandidateSimulationSnapshotV1 {
                input: input.monte_carlo_input.clone(),
                path_context: input.path_context,
                observation,
            });
            self.candidate_snapshot_needs_rehydration = false;
            return Ok(RuntimeProbabilityUpdate::Lifecycle(LifecycleUpdate::None));
        }

        if let Some((episode_id, original_direction, previous_probabilities)) =
            self.opposite_reference()
        {
            let (previous_opposite_probability, opposite_probability, original_probability) =
                crowd_side_probabilities(
                    original_direction,
                    previous_probabilities,
                    crowd_probabilities,
                );
            let raw = input.raw_opposite_evidence;
            if let Some(event) = self.opposite_detector.observe(
                &episode_id,
                original_direction,
                OppositeEvidenceV1 {
                    observed_at_ms: input.observed_at_ms,
                    previous_opposite_probability,
                    opposite_probability,
                    original_probability,
                    aggressive_flow_reversed: raw.aggressive_flow_reversed,
                    cvd_reversed_or_collapsed: raw.cvd_reversed_or_collapsed,
                    zone_reclaimed_or_lost: raw.zone_reclaimed_or_lost,
                    depth_absorption_or_migration: raw.depth_absorption_or_migration,
                    oi_price_support: raw.oi_price_support,
                    original_transmission_failed: raw.original_transmission_failed,
                },
            )? {
                observation.opposite_event_id = Some(event.reverse_event_id);
            }
        }

        let lifecycle_update = self.lifecycle.observe(observation.clone())?;
        if let LifecycleUpdate::ConflictReviewRequested(request) = &lifecycle_update {
            let before = self
                .candidate_snapshot
                .as_ref()
                .ok_or_else(|| anyhow::anyhow!("conflict review has no before snapshot"))?;
            let seed = stable_seed(&request.reverse_event_id);
            let comparison = review_pair(
                &before.input,
                &input.monte_carlo_input,
                self.config.simulation,
                &before.path_context,
                &input.path_context,
                seed,
            )?;
            let original_direction = preferred_event_direction(&before.observation);
            let decision = decide_review(
                &comparison,
                original_direction,
                input.market_transmission,
                input.structure_valid,
                self.config.conflict_decision,
            )?;
            let resolved = self.lifecycle.resolve_conflict(decision, observation)?;
            self.remember_candidate_snapshot(&resolved, &input);
            return Ok(RuntimeProbabilityUpdate::PairedReview {
                comparison: Box::new(comparison),
                lifecycle: resolved,
            });
        }
        self.remember_candidate_snapshot(&lifecycle_update, &input);
        Ok(RuntimeProbabilityUpdate::Lifecycle(lifecycle_update))
    }

    fn remember_candidate_snapshot(
        &mut self,
        update: &LifecycleUpdate,
        input: &ProbabilityRuntimeInputV1,
    ) {
        match update {
            LifecycleUpdate::CandidateCreated(candidate)
            | LifecycleUpdate::CandidateUpdated(candidate) => {
                self.candidate_snapshot = Some(snapshot(candidate, input));
                self.candidate_snapshot_needs_rehydration = false;
            }
            LifecycleUpdate::FormalReleased(_) => {
                self.candidate_snapshot = Some(CandidateSimulationSnapshotV1 {
                    input: input.monte_carlo_input.clone(),
                    path_context: input.path_context,
                    observation: probability_observation(input).ok().unwrap_or_else(|| {
                        unreachable!("formal release requires a ready probability observation")
                    }),
                });
                self.candidate_snapshot_needs_rehydration = false;
            }
            LifecycleUpdate::CandidateCancelled { .. }
            | LifecycleUpdate::SettlementHandedOff(_)
            | LifecycleUpdate::Settled(_) => {
                self.candidate_snapshot = None;
                self.candidate_snapshot_needs_rehydration = false;
            }
            LifecycleUpdate::None
            | LifecycleUpdate::ConflictReviewRequested(_)
            | LifecycleUpdate::DataHeld
            | LifecycleUpdate::DataRecovered
            | LifecycleUpdate::PathEvent(_) => {}
        }
    }

    fn opposite_reference(&self) -> Option<(String, ForecastDirection, CrowdProbabilitiesV1)> {
        match self.lifecycle.state() {
            LifecycleStateV1::Candidate(candidate) => Some((
                candidate.candidate_id.clone(),
                candidate.crowd_direction,
                self.candidate_snapshot
                    .as_ref()
                    .map_or(candidate.latest.crowd_probabilities, |snapshot| {
                        snapshot.observation.crowd_probabilities
                    }),
            )),
            LifecycleStateV1::FormalFrozen(signal) => Some((
                signal.signal_id.clone(),
                signal.crowd_direction,
                self.candidate_snapshot
                    .as_ref()
                    .map_or(signal.probabilities.crowd_probabilities, |snapshot| {
                        snapshot.observation.crowd_probabilities
                    }),
            )),
            LifecycleStateV1::Idle
            | LifecycleStateV1::ConflictReview(_)
            | LifecycleStateV1::DataHold(_)
            | LifecycleStateV1::Cancelled(_)
            | LifecycleStateV1::Settled(_) => None,
        }
    }
}

fn probability_observation(
    input: &ProbabilityRuntimeInputV1,
) -> anyhow::Result<ProbabilityObservationV1> {
    Ok(ProbabilityObservationV1 {
        observation_id: input.observation_id.clone(),
        observed_at_ms: input.observed_at_ms,
        entry_price: input.entry_price,
        crowd_probabilities: CrowdProbabilitiesV1::from_monte_carlo(&input.estimate)?,
        p_up: required(input.estimate.p_up, "p_up")?,
        p_down: required(input.estimate.p_down, "p_down")?,
        p_up_conservative: required(input.estimate.p_up_conservative, "p_up_conservative")?,
        p_down_conservative: required(input.estimate.p_down_conservative, "p_down_conservative")?,
        p_up_batch_agreement: required(
            input.estimate.p_up_batch_agreement,
            "p_up_batch_agreement",
        )?,
        p_down_batch_agreement: required(
            input.estimate.p_down_batch_agreement,
            "p_down_batch_agreement",
        )?,
        market_transmission: input.market_transmission,
        data_ready: true,
        structure_valid: input.structure_valid,
        opposite_event_id: None,
    })
}

fn snapshot(
    candidate: &CandidateStateV1,
    input: &ProbabilityRuntimeInputV1,
) -> CandidateSimulationSnapshotV1 {
    CandidateSimulationSnapshotV1 {
        input: input.monte_carlo_input.clone(),
        path_context: input.path_context,
        observation: candidate.latest.clone(),
    }
}

fn crowd_side_probabilities(
    original_direction: ForecastDirection,
    previous: CrowdProbabilitiesV1,
    current: CrowdProbabilitiesV1,
) -> (f64, f64, f64) {
    match original_direction {
        ForecastDirection::Long => (previous.p_short, current.p_short, current.p_long),
        ForecastDirection::Short => (previous.p_long, current.p_long, current.p_short),
    }
}

fn preferred_event_direction(observation: &ProbabilityObservationV1) -> EventContractDirection {
    if observation.p_up >= observation.p_down {
        EventContractDirection::Up
    } else {
        EventContractDirection::Down
    }
}

fn required(value: Option<f64>, field: &str) -> anyhow::Result<f64> {
    value.ok_or_else(|| anyhow::anyhow!("ready runtime estimate is missing {field}"))
}

fn stable_seed(value: &str) -> u64 {
    let mut hash = 0xcbf29ce484222325u64;
    for byte in value.as_bytes() {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x100000001b3);
    }
    hash.max(1)
}

#[cfg(test)]
mod tests {
    use super::{
        ProbabilityRuntimeConfigV1, ProbabilityRuntimeController, ProbabilityRuntimeInputV1,
        RawOppositeEvidenceV1, RuntimeProbabilityUpdate,
    };
    use crate::crowd_entry::{
        conflict_review::{ConflictDecisionConfigV1, OppositeEpisodeConfigV1},
        forecast::{ForecastDirection, ZoneBand},
        monte_carlo::{
            MonteCarloEstimateV1, MonteCarloParameterSnapshotV1, MonteCarloSimulationConfig,
        },
        monte_carlo_input::{
            MonteCarloInputObservationV1, MonteCarloTradeV1, build_monte_carlo_input,
        },
        path_monte_carlo::CrowdPathContextV1,
        signal_lifecycle::{LifecycleStateV1, LifecycleUpdate, SignalLifecycleConfigV1},
    };

    #[test]
    fn decisive_ready_estimate_releases_a_formal_signal_immediately() {
        let mut controller = ProbabilityRuntimeController::new(config()).unwrap();

        let update = controller
            .observe(runtime_input(1_000, estimate(0.64, 0.24, 0.12, 0.59)))
            .unwrap();

        let RuntimeProbabilityUpdate::Lifecycle(LifecycleUpdate::FormalReleased(signal)) = update
        else {
            panic!("expected formal release");
        };
        assert_eq!(signal.signal_ts_ms, 1_000);
        assert_eq!(signal.target_ts_ms, 601_000);
    }

    #[test]
    fn unresolved_ready_estimate_creates_a_candidate_without_settlement() {
        let mut controller = ProbabilityRuntimeController::new(config()).unwrap();
        let mut estimate = estimate(0.64, 0.24, 0.12, 0.53);
        estimate.p_up_ci_low = Some(0.50);
        estimate.p_up_ci_high = Some(0.56);
        estimate.p_up_conservative = Some(0.50);
        estimate.p_down_conservative = Some(0.44);
        estimate.p_up_batch_agreement = Some(0.60);
        estimate.p_down_batch_agreement = Some(0.40);

        let update = controller.observe(runtime_input(1_000, estimate)).unwrap();

        assert!(matches!(
            update,
            RuntimeProbabilityUpdate::Lifecycle(LifecycleUpdate::CandidateCreated(_))
        ));
        assert!(controller.lifecycle().formal_signal().is_none());
    }

    #[test]
    fn candidate_episode_reuses_seed_across_adjacent_observations() {
        let mut controller = ProbabilityRuntimeController::new(config()).unwrap();
        let first_seed = controller.simulation_seed("observation-1000");
        let mut estimate = estimate(0.64, 0.24, 0.12, 0.53);
        estimate.p_up_ci_low = Some(0.50);
        estimate.p_up_ci_high = Some(0.56);
        estimate.p_up_conservative = Some(0.50);
        estimate.p_down_conservative = Some(0.44);
        estimate.p_up_batch_agreement = Some(0.60);
        estimate.p_down_batch_agreement = Some(0.40);
        controller.observe(runtime_input(1_000, estimate)).unwrap();

        let next_seed = controller.simulation_seed("observation-2000");

        assert_eq!(first_seed, next_seed);
    }

    #[test]
    fn not_ready_estimate_returns_blockers_without_probability() {
        let mut controller = ProbabilityRuntimeController::new(config()).unwrap();
        let estimate = MonteCarloEstimateV1::not_ready(
            7,
            1_000,
            100.0,
            100.0,
            vec!["insufficient_recent_trades".to_owned()],
            MonteCarloParameterSnapshotV1::default(),
        )
        .unwrap();

        let update = controller.observe(runtime_input(1_000, estimate)).unwrap();

        assert_eq!(
            update,
            RuntimeProbabilityUpdate::NotReady(vec!["insufficient_recent_trades".to_owned()])
        );
    }

    #[test]
    fn controller_restores_a_frozen_lifecycle_without_releasing_again() {
        let mut controller = ProbabilityRuntimeController::new(config()).unwrap();
        controller
            .observe(runtime_input(1_000, estimate(0.64, 0.24, 0.12, 0.59)))
            .unwrap();
        let state = controller.lifecycle().state().clone();

        let restored = ProbabilityRuntimeController::from_state(config(), state).unwrap();

        assert_eq!(
            restored.lifecycle().formal_signal(),
            controller.lifecycle().formal_signal()
        );
    }

    #[test]
    fn restored_candidate_rehydrates_before_running_conflict_review() {
        let mut controller = ProbabilityRuntimeController::new(config()).unwrap();
        let mut initial = estimate(0.64, 0.24, 0.12, 0.53);
        initial.p_up_ci_low = Some(0.50);
        initial.p_up_ci_high = Some(0.56);
        initial.p_up_conservative = Some(0.50);
        initial.p_down_conservative = Some(0.44);
        initial.p_up_batch_agreement = Some(0.60);
        initial.p_down_batch_agreement = Some(0.40);
        controller.observe(runtime_input(61_000, initial)).unwrap();
        let LifecycleStateV1::Candidate(_) = controller.lifecycle().state() else {
            panic!("expected candidate before restart");
        };

        let mut restored = ProbabilityRuntimeController::from_state(
            config(),
            controller.lifecycle().state().clone(),
        )
        .unwrap();
        let mut first = runtime_input(62_000, estimate(0.34, 0.56, 0.10, 0.47));
        first.raw_opposite_evidence.aggressive_flow_reversed = true;
        first.raw_opposite_evidence.cvd_reversed_or_collapsed = true;

        let rehydrated = restored.observe(first).unwrap();

        assert!(matches!(
            rehydrated,
            RuntimeProbabilityUpdate::Lifecycle(LifecycleUpdate::None)
        ));
        let mut second = runtime_input(63_000, estimate(0.18, 0.72, 0.10, 0.41));
        second.raw_opposite_evidence.aggressive_flow_reversed = true;
        second.raw_opposite_evidence.cvd_reversed_or_collapsed = true;

        assert!(matches!(
            restored.observe(second).unwrap(),
            RuntimeProbabilityUpdate::PairedReview { .. }
        ));
    }

    #[test]
    fn settlement_rearms_probability_runtime() {
        let mut controller = ProbabilityRuntimeController::new(config()).unwrap();
        controller
            .observe(runtime_input(1_000, estimate(0.64, 0.24, 0.12, 0.59)))
            .unwrap();

        let settled = controller.settle("settlement-1").unwrap();

        assert!(matches!(
            settled,
            RuntimeProbabilityUpdate::Lifecycle(LifecycleUpdate::Settled(_))
        ));
        let next = controller
            .observe(runtime_input(700_000, estimate(0.64, 0.24, 0.12, 0.59)))
            .unwrap();
        assert!(matches!(
            next,
            RuntimeProbabilityUpdate::Lifecycle(LifecycleUpdate::FormalReleased(_))
        ));
    }

    #[test]
    fn target_handoff_rearms_probability_runtime_without_a_result() {
        let mut controller = ProbabilityRuntimeController::new(config()).unwrap();
        controller
            .observe(runtime_input(1_000, estimate(0.64, 0.24, 0.12, 0.59)))
            .unwrap();
        let target = controller.lifecycle().formal_signal().unwrap().target_ts_ms;

        let handed_off = controller.handoff_to_settlement(target).unwrap();

        assert!(matches!(
            handed_off,
            RuntimeProbabilityUpdate::Lifecycle(LifecycleUpdate::SettlementHandedOff(_))
        ));
        let next = controller
            .observe(runtime_input(target + 1, estimate(0.64, 0.24, 0.12, 0.59)))
            .unwrap();
        assert!(matches!(
            next,
            RuntimeProbabilityUpdate::Lifecycle(LifecycleUpdate::FormalReleased(_))
        ));
    }

    #[test]
    fn frozen_signal_emits_path_conflict_only_for_material_opposite_event() {
        let mut controller = ProbabilityRuntimeController::new(config()).unwrap();
        controller
            .observe(runtime_input(1_000, estimate(0.64, 0.24, 0.12, 0.59)))
            .unwrap();
        let quiet = controller
            .observe(runtime_input(2_000, estimate(0.48, 0.42, 0.10, 0.51)))
            .unwrap();
        assert!(matches!(
            quiet,
            RuntimeProbabilityUpdate::Lifecycle(LifecycleUpdate::None)
        ));

        let mut opposite = runtime_input(3_000, estimate(0.22, 0.68, 0.10, 0.41));
        opposite.raw_opposite_evidence.aggressive_flow_reversed = true;
        opposite.raw_opposite_evidence.cvd_reversed_or_collapsed = true;
        let event = controller.observe(opposite).unwrap();

        assert!(matches!(
            event,
            RuntimeProbabilityUpdate::Lifecycle(LifecycleUpdate::PathEvent(_))
        ));
    }

    fn config() -> ProbabilityRuntimeConfigV1 {
        ProbabilityRuntimeConfigV1 {
            lifecycle: SignalLifecycleConfigV1 {
                candidate_min_crowd_probability: 0.55,
                formal_min_conservative_probability: 0.55,
                min_probability_gap: 0.08,
                min_batch_direction_agreement: 0.80,
            },
            opposite_episode: OppositeEpisodeConfigV1 {
                min_opposite_probability: 0.55,
                min_probability_migration: 0.08,
                min_evidence_categories: 2,
                recovery_original_probability: 0.55,
                recovery_opposite_probability: 0.45,
            },
            conflict_decision: ConflictDecisionConfigV1 {
                formal_min_conservative_probability: 0.55,
                min_probability_gap: 0.08,
                min_reverse_migration: 0.08,
                min_batch_direction_agreement: 0.80,
            },
            simulation: MonteCarloSimulationConfig {
                path_count: 1_000,
                batch_count: 10,
                step_secs: 5,
                advice_threshold: 0.57,
            },
        }
    }

    fn estimate(p_long: f64, p_short: f64, p_inactive: f64, p_up: f64) -> MonteCarloEstimateV1 {
        let mut estimate = MonteCarloEstimateV1::ready(
            7,
            1_000,
            100.0,
            100.0,
            p_long,
            p_short,
            p_inactive,
            p_up,
            1.0 - p_up,
            p_up - 0.03,
            p_up + 0.03,
            MonteCarloParameterSnapshotV1::default(),
        )
        .unwrap();
        estimate.p_up_batch_agreement = Some(if p_up > 0.5 { 0.90 } else { 0.10 });
        estimate.p_down_batch_agreement = Some(if p_up < 0.5 { 0.90 } else { 0.10 });
        estimate
    }

    fn runtime_input(
        observed_at_ms: i64,
        estimate: MonteCarloEstimateV1,
    ) -> ProbabilityRuntimeInputV1 {
        let recent_trades = (0..30)
            .map(|index| MonteCarloTradeV1 {
                aggregate_trade_id: index,
                ts_ms: observed_at_ms - 30_000 + index as i64 * 1_000,
                price: 100.0 + ((index % 5) as f64 - 2.0) * 0.02,
                quantity: 1.0 + (index % 3) as f64,
                aggressive_buy: index % 2 == 0,
            })
            .collect();
        let monte_carlo_input = build_monte_carlo_input(
            MonteCarloInputObservationV1 {
                contract_id: format!("candidate-{observed_at_ms}"),
                observed_at_ms,
                target_ts_ms: observed_at_ms + 600_000,
                window_open_price: 100.0,
                signal_price: 100.0,
                recent_trades,
                aggressive_buy_qty_10s: 36.0,
                aggressive_sell_qty_10s: 4.0,
                aggressive_buy_qty_60s: 90.0,
                aggressive_sell_qty_60s: 50.0,
                flow_windows: Vec::new(),
                price_change_60s_bps: Some(2.0),
                realized_volatility_60s_bps: Some(2.0),
                realized_volatility_180s_bps: None,
                realized_volatility_600s_bps: Some(6.0),
                visible_bid_depth_qty: 100.0,
                visible_ask_depth_qty: 100.0,
                bid_change_pct_30s: Some(0.0),
                ask_change_pct_30s: Some(0.0),
                oi_change_pct: None,
                oi_is_stale: true,
            },
            20,
        )
        .unwrap();
        ProbabilityRuntimeInputV1 {
            observation_id: format!("observation-{observed_at_ms}"),
            observed_at_ms,
            entry_price: 100.0,
            estimate,
            monte_carlo_input,
            path_context: CrowdPathContextV1 {
                primary_direction: ForecastDirection::Long,
                entry_zone: ZoneBand::normalized(100.0, 10.0).unwrap(),
                adverse_liquidity_zone: ZoneBand::normalized(99.5, 10.0).unwrap(),
            },
            market_transmission: true,
            structure_valid: true,
            raw_opposite_evidence: RawOppositeEvidenceV1::default(),
        }
    }
}
