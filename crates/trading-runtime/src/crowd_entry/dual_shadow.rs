use anyhow::{bail, ensure};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

pub const DUAL_SHADOW_STATE_VERSION: &str = "crowd_entry_dual_shadow_state.v1";
pub const DUAL_SHADOW_HORIZON_MS: i64 = 600_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ShadowModelKindV1 {
    V5,
    V6,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ShadowEvaluationReadinessV1 {
    Ready,
    NotReady,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ShadowModelEvaluationV1 {
    pub model: ShadowModelKindV1,
    pub observed_at_ms: i64,
    pub readiness: ShadowEvaluationReadinessV1,
    pub p_up: Option<f64>,
    pub blockers: Vec<String>,
}

impl ShadowModelEvaluationV1 {
    pub fn ready(model: ShadowModelKindV1, observed_at_ms: i64, p_up: f64) -> Self {
        Self {
            model,
            observed_at_ms,
            readiness: ShadowEvaluationReadinessV1::Ready,
            p_up: Some(p_up),
            blockers: Vec::new(),
        }
    }

    pub fn not_ready(model: ShadowModelKindV1, observed_at_ms: i64, blockers: Vec<String>) -> Self {
        Self {
            model,
            observed_at_ms,
            readiness: ShadowEvaluationReadinessV1::NotReady,
            p_up: None,
            blockers,
        }
    }

    fn validate(
        &self,
        expected_model: ShadowModelKindV1,
        observed_at_ms: i64,
    ) -> anyhow::Result<()> {
        ensure!(
            self.model == expected_model,
            "dual-shadow model kind mismatch"
        );
        ensure!(
            self.observed_at_ms == observed_at_ms,
            "dual-shadow evaluation timestamp does not match the opportunity frame"
        );
        match self.readiness {
            ShadowEvaluationReadinessV1::Ready => {
                let probability = self.p_up.ok_or_else(|| {
                    anyhow::anyhow!("ready dual-shadow evaluation has no probability")
                })?;
                ensure!(
                    probability.is_finite() && (0.0..=1.0).contains(&probability),
                    "dual-shadow probability is invalid"
                );
            }
            ShadowEvaluationReadinessV1::NotReady => {
                ensure!(
                    self.p_up.is_none(),
                    "not-ready dual-shadow evaluation contains a probability"
                );
                ensure!(
                    self.blockers.iter().any(|item| !item.trim().is_empty()),
                    "not-ready dual-shadow evaluation has no blocker"
                );
            }
        }
        Ok(())
    }

    fn is_ready(&self) -> bool {
        self.readiness == ShadowEvaluationReadinessV1::Ready
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DualShadowCandidateV1 {
    pub episode_id: String,
    pub symbol: String,
    pub observed_at_ms: i64,
    pub expires_at_ms: i64,
    pub trigger_price: f64,
}

impl DualShadowCandidateV1 {
    fn validate(&self) -> anyhow::Result<()> {
        ensure!(
            !self.episode_id.trim().is_empty(),
            "dual-shadow episode ID is empty"
        );
        ensure!(
            !self.symbol.trim().is_empty(),
            "dual-shadow symbol is empty"
        );
        ensure!(
            self.observed_at_ms > 0,
            "dual-shadow observation time is invalid"
        );
        ensure!(
            self.expires_at_ms > self.observed_at_ms,
            "dual-shadow candidate expiry is not after its observation"
        );
        ensure!(
            self.trigger_price.is_finite() && self.trigger_price > 0.0,
            "dual-shadow trigger price is invalid"
        );
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DualShadowObservationV1 {
    pub candidate: DualShadowCandidateV1,
    pub v5: ShadowModelEvaluationV1,
    pub v6: ShadowModelEvaluationV1,
}

impl DualShadowObservationV1 {
    fn validate(&self) -> anyhow::Result<()> {
        self.candidate.validate()?;
        self.v5
            .validate(ShadowModelKindV1::V5, self.candidate.observed_at_ms)?;
        self.v6
            .validate(ShadowModelKindV1::V6, self.candidate.observed_at_ms)?;
        Ok(())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DualShadowOpportunityStatusV1 {
    Active,
    HandedOff,
    Expired,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DualShadowOpportunityV1 {
    pub opportunity_id: String,
    pub episode_id: String,
    pub symbol: String,
    pub opened_at_ms: i64,
    pub expires_at_ms: i64,
    pub trigger_price: f64,
    pub status: DualShadowOpportunityStatusV1,
    pub closed_at_ms: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ShadowProbabilityFreezeV1 {
    pub freeze_id: String,
    pub settlement_id: String,
    pub opportunity_id: String,
    pub model: ShadowModelKindV1,
    pub signal_ts_ms: i64,
    pub target_ts_ms: i64,
    pub trigger_price: f64,
    pub p_up: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ShadowComparisonFreezeV1 {
    pub comparison_id: String,
    pub settlement_id: String,
    pub opportunity_id: String,
    pub signal_ts_ms: i64,
    pub target_ts_ms: i64,
    pub trigger_price: f64,
    pub v5: ShadowProbabilityFreezeV1,
    pub v6: ShadowProbabilityFreezeV1,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DualShadowStateV1 {
    pub schema_version: String,
    pub opportunity: Option<DualShadowOpportunityV1>,
    pub v5_first_ready: Option<ShadowProbabilityFreezeV1>,
    pub v6_first_ready: Option<ShadowProbabilityFreezeV1>,
    pub comparison: Option<ShadowComparisonFreezeV1>,
}

impl Default for DualShadowStateV1 {
    fn default() -> Self {
        Self {
            schema_version: DUAL_SHADOW_STATE_VERSION.to_owned(),
            opportunity: None,
            v5_first_ready: None,
            v6_first_ready: None,
            comparison: None,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct DualShadowUpdateV1 {
    pub new_opportunity: Option<DualShadowOpportunityV1>,
    pub new_model_freezes: Vec<ShadowProbabilityFreezeV1>,
    pub new_comparison: Option<ShadowComparisonFreezeV1>,
}

#[derive(Debug, Clone)]
pub struct DualShadowEngine {
    state: DualShadowStateV1,
}

impl Default for DualShadowEngine {
    fn default() -> Self {
        Self::new()
    }
}

impl DualShadowEngine {
    pub fn new() -> Self {
        Self {
            state: DualShadowStateV1::default(),
        }
    }

    pub fn from_state(state: DualShadowStateV1) -> anyhow::Result<Self> {
        ensure!(
            state.schema_version == DUAL_SHADOW_STATE_VERSION,
            "unsupported dual-shadow state version {}",
            state.schema_version
        );
        Ok(Self { state })
    }

    pub fn state(&self) -> &DualShadowStateV1 {
        &self.state
    }

    pub fn observe(
        &mut self,
        observation: DualShadowObservationV1,
    ) -> anyhow::Result<DualShadowUpdateV1> {
        observation.validate()?;
        self.expire_due(observation.candidate.observed_at_ms);

        let should_open = match self.state.opportunity.as_ref() {
            None => true,
            Some(active)
                if active.status == DualShadowOpportunityStatusV1::Active
                    && active.episode_id == observation.candidate.episode_id =>
            {
                false
            }
            Some(active) if active.status == DualShadowOpportunityStatusV1::Active => {
                return Ok(DualShadowUpdateV1::default());
            }
            Some(closed) if closed.episode_id == observation.candidate.episode_id => {
                return Ok(DualShadowUpdateV1::default());
            }
            Some(_) => true,
        };

        let mut update = DualShadowUpdateV1::default();
        if should_open {
            let opportunity = opportunity_from_candidate(&observation.candidate);
            self.state.opportunity = Some(opportunity.clone());
            self.state.v5_first_ready = None;
            self.state.v6_first_ready = None;
            self.state.comparison = None;
            update.new_opportunity = Some(opportunity);
        }

        let opportunity = self
            .state
            .opportunity
            .as_ref()
            .expect("dual-shadow opportunity was opened")
            .clone();
        ensure!(
            opportunity.status == DualShadowOpportunityStatusV1::Active,
            "dual-shadow opportunity is not active"
        );
        ensure!(
            opportunity.symbol == observation.candidate.symbol,
            "dual-shadow symbol changed inside one episode"
        );

        if self.state.v5_first_ready.is_none() && observation.v5.is_ready() {
            let freeze = model_freeze(&opportunity, &observation.v5, "first-ready")?;
            self.state.v5_first_ready = Some(freeze.clone());
            update.new_model_freezes.push(freeze);
        }
        if self.state.v6_first_ready.is_none() && observation.v6.is_ready() {
            let freeze = model_freeze(&opportunity, &observation.v6, "first-ready")?;
            self.state.v6_first_ready = Some(freeze.clone());
            update.new_model_freezes.push(freeze);
        }
        if self.state.comparison.is_none() && observation.v5.is_ready() && observation.v6.is_ready()
        {
            let comparison = comparison_freeze(&opportunity, &observation.v5, &observation.v6)?;
            self.state.comparison = Some(comparison.clone());
            update.new_comparison = Some(comparison);
        }
        Ok(update)
    }

    pub fn mark_handed_off(
        &mut self,
        opportunity_id: &str,
        handed_off_at_ms: i64,
    ) -> anyhow::Result<bool> {
        let Some(opportunity) = self.state.opportunity.as_mut() else {
            bail!("no dual-shadow opportunity exists");
        };
        ensure!(
            opportunity.opportunity_id == opportunity_id,
            "dual-shadow opportunity ID does not match"
        );
        ensure!(
            handed_off_at_ms >= opportunity.opened_at_ms,
            "dual-shadow handoff predates the opportunity"
        );
        if opportunity.status != DualShadowOpportunityStatusV1::Active {
            return Ok(false);
        }
        opportunity.status = DualShadowOpportunityStatusV1::HandedOff;
        opportunity.closed_at_ms = Some(handed_off_at_ms);
        Ok(true)
    }

    fn expire_due(&mut self, observed_at_ms: i64) -> bool {
        let Some(opportunity) = self.state.opportunity.as_mut() else {
            return false;
        };
        if opportunity.status != DualShadowOpportunityStatusV1::Active
            || observed_at_ms < opportunity.expires_at_ms
        {
            return false;
        }
        opportunity.status = DualShadowOpportunityStatusV1::Expired;
        opportunity.closed_at_ms = Some(observed_at_ms);
        true
    }
}

fn opportunity_from_candidate(candidate: &DualShadowCandidateV1) -> DualShadowOpportunityV1 {
    DualShadowOpportunityV1 {
        opportunity_id: stable_id(
            "opportunity",
            &[candidate.episode_id.as_str(), candidate.symbol.as_str()],
        ),
        episode_id: candidate.episode_id.clone(),
        symbol: candidate.symbol.clone(),
        opened_at_ms: candidate.observed_at_ms,
        expires_at_ms: candidate.expires_at_ms,
        trigger_price: candidate.trigger_price,
        status: DualShadowOpportunityStatusV1::Active,
        closed_at_ms: None,
    }
}

fn model_freeze(
    opportunity: &DualShadowOpportunityV1,
    evaluation: &ShadowModelEvaluationV1,
    freeze_kind: &str,
) -> anyhow::Result<ShadowProbabilityFreezeV1> {
    let model = match evaluation.model {
        ShadowModelKindV1::V5 => "v5",
        ShadowModelKindV1::V6 => "v6",
    };
    let signal_ts_ms = evaluation.observed_at_ms;
    let target_ts_ms = signal_ts_ms
        .checked_add(DUAL_SHADOW_HORIZON_MS)
        .ok_or_else(|| anyhow::anyhow!("dual-shadow target timestamp overflow"))?;
    let freeze_id = stable_id(
        freeze_kind,
        &[
            opportunity.opportunity_id.as_str(),
            model,
            &signal_ts_ms.to_string(),
        ],
    );
    Ok(ShadowProbabilityFreezeV1 {
        settlement_id: stable_id("settlement", &[freeze_id.as_str()]),
        freeze_id,
        opportunity_id: opportunity.opportunity_id.clone(),
        model: evaluation.model,
        signal_ts_ms,
        target_ts_ms,
        trigger_price: opportunity.trigger_price,
        p_up: evaluation
            .p_up
            .expect("validated ready evaluation has probability"),
    })
}

fn comparison_freeze(
    opportunity: &DualShadowOpportunityV1,
    v5: &ShadowModelEvaluationV1,
    v6: &ShadowModelEvaluationV1,
) -> anyhow::Result<ShadowComparisonFreezeV1> {
    ensure!(
        v5.observed_at_ms == v6.observed_at_ms,
        "dual-shadow comparison evaluations do not share one timestamp"
    );
    let signal_ts_ms = v5.observed_at_ms;
    let target_ts_ms = signal_ts_ms
        .checked_add(DUAL_SHADOW_HORIZON_MS)
        .ok_or_else(|| anyhow::anyhow!("dual-shadow comparison target timestamp overflow"))?;
    let comparison_id = stable_id(
        "comparison",
        &[
            opportunity.opportunity_id.as_str(),
            &signal_ts_ms.to_string(),
        ],
    );
    Ok(ShadowComparisonFreezeV1 {
        settlement_id: stable_id("settlement", &[comparison_id.as_str()]),
        comparison_id,
        opportunity_id: opportunity.opportunity_id.clone(),
        signal_ts_ms,
        target_ts_ms,
        trigger_price: opportunity.trigger_price,
        v5: model_freeze(opportunity, v5, "comparison-leg")?,
        v6: model_freeze(opportunity, v6, "comparison-leg")?,
    })
}

fn stable_id(namespace: &str, parts: &[&str]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(DUAL_SHADOW_STATE_VERSION.as_bytes());
    hasher.update([0]);
    hasher.update(namespace.as_bytes());
    for part in parts {
        hasher.update([0]);
        hasher.update(part.as_bytes());
    }
    format!("sha256:{:x}", hasher.finalize())
}
