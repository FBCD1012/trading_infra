use super::*;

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
    let mut hash = StableFnv1a64::new();
    for part in [protocol, artifact_id, candidate_id] {
        hash.update(part.as_bytes());
        hash.update(&[0xff]);
    }
    hash.update(&evaluation_ts_ms.to_le_bytes());
    hash.finish().max(1)
}
