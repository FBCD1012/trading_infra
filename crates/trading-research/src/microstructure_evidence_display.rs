use anyhow::{ensure, Result};
use serde::{Deserialize, Serialize};
use trading_core::{
    microstructure_evidence::{
        ComponentAvailabilityV1, MicrostructureEvidenceV1, WallEvidenceCompletenessV1,
    },
    oos_kernel::sha256_prefixed,
    MarketDirection,
};

use crate::descriptive_market_state::{
    DescriptiveLabelV1, DescriptiveMarketStateV1, PROTOCOL as STATE_PROTOCOL,
};

pub const PROTOCOL: &str = "microstructure_evidence_display.v1";

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PersistedModelDisplayV1 {
    pub model_identity: String,
    pub route: String,
    pub direction: Option<String>,
    pub probability_text: Option<String>,
    pub blocker: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PersistedLifecycleDisplayV1 {
    pub status: String,
    pub phase: String,
    pub target_text: Option<String>,
    pub settlement_text: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct EvidenceDisplayFrameV1 {
    pub protocol: String,
    pub fingerprint_sha256: String,
    pub lines: [String; 4],
}

fn validate_text(name: &str, value: &str) -> Result<()> {
    ensure!(!value.trim().is_empty(), "{name}_EMPTY");
    ensure!(
        !value.chars().any(char::is_control),
        "{name}_CONTROL_CHARACTER"
    );
    Ok(())
}

fn validate_optional_text(name: &str, value: Option<&str>) -> Result<()> {
    if let Some(value) = value {
        validate_text(name, value)?;
    }
    Ok(())
}

fn unavailable_reason<T>(
    component: &trading_core::microstructure_evidence::EvidenceComponentV1<T>,
) -> Option<&str> {
    match &component.availability {
        ComponentAvailabilityV1::Available => None,
        ComponentAvailabilityV1::Unavailable { reason } => Some(reason),
    }
}

fn simple_component<T>(
    name: &str,
    component: &trading_core::microstructure_evidence::EvidenceComponentV1<T>,
) -> String {
    match unavailable_reason(component) {
        Some(reason) => format!("{name}=不可用({reason})"),
        None => format!("{name}=可用"),
    }
}

fn evidence_line(evidence: &MicrostructureEvidenceV1) -> String {
    let depth = match &evidence.depth.facts {
        Some(depth) => format!(
            "深度=可用(连续半径 {:.4}bps)",
            depth.common_certified_radius_bps
        ),
        None => format!(
            "深度=不可用({})",
            unavailable_reason(&evidence.depth).unwrap_or("DEPTH_FACTS_MISSING")
        ),
    };
    let wall = match &evidence.wall.facts {
        Some(wall) => match wall.completeness {
            WallEvidenceCompletenessV1::SampledProjection => "墙=采样投影".to_owned(),
            WallEvidenceCompletenessV1::CompleteEventHistory => "墙=完整事件史".to_owned(),
        },
        None => format!(
            "墙=不可用({})",
            unavailable_reason(&evidence.wall).unwrap_or("WALL_FACTS_MISSING")
        ),
    };
    format!(
        "证据 {}｜{}｜{depth}｜{wall}｜{}",
        simple_component("成交", &evidence.trade),
        simple_component("响应", &evidence.response),
        simple_component("状态环境", &evidence.regime),
    )
}

fn direction_text(direction: Option<MarketDirection>) -> &'static str {
    match direction {
        Some(MarketDirection::Long) => "多向",
        Some(MarketDirection::Short) => "空向",
        Some(MarketDirection::Range) => "区间",
        None => "--",
    }
}

fn label_text(label: DescriptiveLabelV1) -> &'static str {
    match label {
        DescriptiveLabelV1::DirectionalPressureWithResponse => "压力与价格响应同向",
        DescriptiveLabelV1::PressureWithResponseDecay => "成交压力持续但价格响应衰减",
        DescriptiveLabelV1::OpposingAbsorptionEvidence => "对手侧吸收证据（采样）",
        DescriptiveLabelV1::LiquidityWithdrawal => "对手侧流动性撤退",
        DescriptiveLabelV1::ConflictedOrDisordered => "多尺度冲突/无序",
        DescriptiveLabelV1::InsufficientEvidence => "证据不足",
    }
}

fn model_line(model: &PersistedModelDisplayV1) -> Result<String> {
    validate_text("MODEL_IDENTITY", &model.model_identity)?;
    validate_text("MODEL_ROUTE", &model.route)?;
    validate_optional_text("MODEL_DIRECTION", model.direction.as_deref())?;
    validate_optional_text("MODEL_PROBABILITY", model.probability_text.as_deref())?;
    validate_optional_text("MODEL_BLOCKER", model.blocker.as_deref())?;

    match (
        model.direction.as_deref(),
        model.probability_text.as_deref(),
        model.blocker.as_deref(),
    ) {
        (Some(direction), Some(probability), None) => Ok(format!(
            "模型 {direction} {probability}｜路线 {}｜{}",
            model.route, model.model_identity
        )),
        (None, None, Some(blocker)) => Ok(format!(
            "模型 不可用({blocker})｜路线 {}｜{}",
            model.route, model.model_identity
        )),
        _ => anyhow::bail!("MODEL_DISPLAY_STATE"),
    }
}

fn lifecycle_line(lifecycle: &PersistedLifecycleDisplayV1) -> Result<String> {
    validate_text("LIFECYCLE_STATUS", &lifecycle.status)?;
    validate_text("LIFECYCLE_PHASE", &lifecycle.phase)?;
    validate_optional_text("LIFECYCLE_TARGET", lifecycle.target_text.as_deref())?;
    validate_optional_text("LIFECYCLE_SETTLEMENT", lifecycle.settlement_text.as_deref())?;

    let mut line = format!("生命周期 {}｜{}", lifecycle.status, lifecycle.phase);
    if let Some(target) = &lifecycle.target_text {
        line.push_str("｜目标 ");
        line.push_str(target);
    }
    if let Some(settlement) = &lifecycle.settlement_text {
        line.push_str("｜结算 ");
        line.push_str(settlement);
    }
    Ok(line)
}

pub fn render(
    evidence: &MicrostructureEvidenceV1,
    state: &DescriptiveMarketStateV1,
    model: &PersistedModelDisplayV1,
    lifecycle: &PersistedLifecycleDisplayV1,
) -> Result<EvidenceDisplayFrameV1> {
    evidence.validate()?;
    ensure!(state.protocol == STATE_PROTOCOL, "DISPLAY_STATE_PROTOCOL");
    ensure!(
        state.evidence_identity_sha256 == evidence.identity_sha256,
        "DISPLAY_EVIDENCE_STATE_IDENTITY"
    );

    let lines = [
        evidence_line(evidence),
        format!(
            "状态 {}｜{}",
            label_text(state.label),
            direction_text(state.direction)
        ),
        model_line(model)?,
        lifecycle_line(lifecycle)?,
    ];
    let fingerprint_sha256 = sha256_prefixed(&serde_json::to_vec(&(PROTOCOL, &lines))?);
    Ok(EvidenceDisplayFrameV1 {
        protocol: PROTOCOL.into(),
        fingerprint_sha256,
        lines,
    })
}

pub fn render_if_changed(
    previous_fingerprint: Option<&str>,
    evidence: &MicrostructureEvidenceV1,
    state: &DescriptiveMarketStateV1,
    model: &PersistedModelDisplayV1,
    lifecycle: &PersistedLifecycleDisplayV1,
) -> Result<Option<EvidenceDisplayFrameV1>> {
    let frame = render(evidence, state, model, lifecycle)?;
    if previous_fingerprint == Some(frame.fingerprint_sha256.as_str()) {
        Ok(None)
    } else {
        Ok(Some(frame))
    }
}
