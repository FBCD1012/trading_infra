use super::*;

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
