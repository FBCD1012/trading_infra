use std::{collections::BTreeSet, fs, path::Path};

use anyhow::{ensure, Context};
use serde::{Deserialize, Serialize};
use trading_core::{oos_kernel::serialized_sha256_prefixed, probability_metrics::binary_log_loss};
use trading_infra::storage::{
    atomic_json,
    managed_csv::{CsvHeaderPolicy, IdempotentCsvLedger},
};

use crate::{
    ten_minute_joint_shadow::{
        load_joint_shadow_state, InputStatusV1, JointEvaluationV1, JointShadowEventV1,
        JointShadowStateV1,
    },
    ten_minute_m2::M2LiveOutcome,
};

use super::{
    predict_joint_probability, JointProbabilityArtifactV1, JointProbabilityRowV1,
    JointProbabilitySourceTierV1, JOINT_PROBABILITY_SCHEMA_V1,
};

pub const JOINT_PROBABILITY_OOS_SCHEMA_V1: &str = "ten_minute_joint_probability_future_oos.v1";
pub const JOINT_PROBABILITY_OOS_STATE_FILE: &str = "joint_probability_oos_state_v1.json";
pub const JOINT_PROBABILITY_OOS_IDENTITY_FILE: &str = "joint_probability_oos_identity_v1.json";
pub const JOINT_PROBABILITY_OOS_REPORT_FILE: &str = "joint_probability_oos_report_v1.json";
pub const JOINT_PROBABILITY_OOS_PREDICTIONS_FILE: &str = "joint_probability_oos_predictions_v1.csv";
pub const JOINT_PROBABILITY_OOS_SETTLEMENTS_FILE: &str = "joint_probability_oos_settlements_v1.csv";

#[derive(Debug, Default)]
pub struct JointProbabilityTerminalRenderer {
    seen: BTreeSet<String>,
    transient_active: bool,
}

impl JointProbabilityTerminalRenderer {
    pub fn render(&mut self, records: Vec<(String, String)>, is_tty: bool) -> String {
        if !is_tty {
            return records
                .into_iter()
                .filter_map(|(key, line)| self.seen.insert(key).then_some(format!("{line}\n")))
                .collect();
        }

        let mut permanent = Vec::new();
        let mut transient = None;
        for (key, line) in records {
            if is_transient_record(&key) {
                transient = Some(line);
            } else if self.seen.insert(key) {
                permanent.push(line);
            }
        }

        let mut output = String::new();
        if !permanent.is_empty() {
            if self.transient_active {
                output.push_str("\r\x1b[2K");
                self.transient_active = false;
            }
            for line in permanent {
                output.push_str(&line);
                output.push('\n');
            }
        }
        if let Some(line) = transient {
            output.push_str("\r\x1b[2K");
            output.push_str(&line);
            self.transient_active = true;
        } else if self.transient_active {
            output.push_str("\r\x1b[2K");
            self.transient_active = false;
        }
        output
    }

    pub fn finish(&mut self, is_tty: bool) -> &'static str {
        if is_tty && self.transient_active {
            self.transient_active = false;
            "\n"
        } else {
            ""
        }
    }
}

fn is_transient_record(key: &str) -> bool {
    key.starts_with("window:")
        || key.starts_with("heartbeat:")
        || key.starts_with("waiting-window:")
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct JointProbabilityOosIdentityV1 {
    pub schema_version: String,
    pub artifact_sha256: String,
    pub model_version: String,
    pub trained_through_ms: i64,
    pub joint_shadow_identity_sha256: String,
    pub created_at_ms: i64,
    pub identity_sha256: String,
    pub actionable: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct JointProbabilityOosPredictionV1 {
    pub event_id: String,
    pub window_start_ms: i64,
    pub target_settlement_ms: i64,
    pub prediction_time_ms: i64,
    pub up_probability: f64,
    pub m2_up_probability: f64,
    pub m3_up_probability: f64,
    pub source_record_id: String,
    pub settlement_time_ms: Option<i64>,
    pub actual_up: Option<bool>,
    pub flat: bool,
    pub hit: Option<bool>,
    pub brier: Option<f64>,
    pub log_loss: Option<f64>,
    pub actionable: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct JointProbabilityOosStateV1 {
    pub schema_version: String,
    pub identity: JointProbabilityOosIdentityV1,
    pub updated_at_ms: i64,
    pub predictions: Vec<JointProbabilityOosPredictionV1>,
    pub actionable: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct JointProbabilityOosReportV1 {
    pub schema_version: String,
    pub identity_sha256: String,
    pub predictions: usize,
    pub settled: usize,
    pub pending: usize,
    pub flat: usize,
    pub brier: Option<f64>,
    pub log_loss: Option<f64>,
    pub accuracy: Option<f64>,
    pub release_ready: bool,
    pub blockers: Vec<String>,
    pub actionable: bool,
}

#[derive(Debug, Clone)]
pub struct JointProbabilityOosUpdateV1 {
    pub state: JointProbabilityOosStateV1,
    pub report: JointProbabilityOosReportV1,
    pub new_predictions: usize,
    pub new_settlements: usize,
    pub source_age_ms: i64,
    pub source_stale_after_ms: i64,
    pub latest_source_evaluation: Option<JointEvaluationV1>,
}

pub fn load_joint_probability_artifact(path: &Path) -> anyhow::Result<JointProbabilityArtifactV1> {
    let artifact: JointProbabilityArtifactV1 = atomic_json::read(path).with_context(|| {
        format!(
            "failed to load joint probability artifact {}",
            path.display()
        )
    })?;
    artifact.validate()?;
    Ok(artifact)
}

pub fn load_joint_probability_oos_state(
    output_dir: &Path,
) -> anyhow::Result<JointProbabilityOosStateV1> {
    let state: JointProbabilityOosStateV1 =
        atomic_json::read(&output_dir.join(JOINT_PROBABILITY_OOS_STATE_FILE))?;
    validate_state(&state)?;
    Ok(state)
}

pub fn update_joint_probability_oos(
    artifact: &JointProbabilityArtifactV1,
    joint_shadow_dir: &Path,
    output_dir: &Path,
    now_ms: i64,
) -> anyhow::Result<JointProbabilityOosUpdateV1> {
    artifact.validate()?;
    let joint = load_joint_shadow_state(joint_shadow_dir)?;
    let expected_identity = build_identity(artifact, &joint, now_ms)?;
    let state_path = output_dir.join(JOINT_PROBABILITY_OOS_STATE_FILE);
    let state_was_new = !state_path.exists();
    let mut state = if !state_was_new {
        let state = load_joint_probability_oos_state(output_dir)?;
        ensure!(
            state.identity.artifact_sha256 == expected_identity.artifact_sha256
                && state.identity.joint_shadow_identity_sha256
                    == expected_identity.joint_shadow_identity_sha256,
            "joint probability OOS identity changed; use a new output directory"
        );
        state
    } else {
        JointProbabilityOosStateV1 {
            schema_version: JOINT_PROBABILITY_OOS_SCHEMA_V1.into(),
            identity: expected_identity,
            updated_at_ms: now_ms,
            predictions: Vec::new(),
            actionable: false,
        }
    };

    let mut new_predictions = 0;
    let mut new_settlements = 0;
    let source_age_ms = now_ms.saturating_sub(joint.updated_at_ms);
    let source_stale_after_ms = joint.identity.policy.source_state_stale_after_ms;
    let source_is_fresh = (0..=source_stale_after_ms).contains(&source_age_ms);
    for event in &joint.events {
        // Wall-clock rollback or future-dated upstream data must never be
        // interpreted as available evidence, including settlement evidence.
        if joint.updated_at_ms > now_ms
            || event.first_observed_at_ms > now_ms
            || event.last_updated_at_ms > now_ms
            || state.updated_at_ms > now_ms
            || state.identity.created_at_ms > now_ms
        {
            continue;
        }
        if event.evaluation.status != InputStatusV1::Complete
            || !event.evaluation.reasons.is_empty()
            || event.evaluation.input.target_settlement_ms <= artifact.trained_through_ms
        {
            continue;
        }
        if let Some(existing) = state
            .predictions
            .iter_mut()
            .find(|prediction| prediction.source_record_id == event.record_id)
        {
            if existing.settlement_time_ms.is_none() && attach_settlement(existing, event)? {
                new_settlements += 1;
            }
            continue;
        }
        // Existing predictions may settle late, but a new prediction must be
        // recorded before its deadline and before an outcome is available.
        if now_ms >= event.evaluation.input.target_settlement_ms || event.settlement.is_some() {
            continue;
        }
        if !source_is_fresh {
            continue;
        }
        let input = &event.evaluation.input;
        if [
            input.m2.as_ref().map(|v| v.observation_time_ms),
            input.m3.as_ref().map(|v| v.observation_time_ms),
            input.path_m2.as_ref().map(|v| v.observation_time_ms),
            input.path_m3.as_ref().map(|v| v.observation_time_ms),
        ]
        .into_iter()
        .flatten()
        .any(|observed_at| observed_at > now_ms)
        {
            continue;
        }
        // Never let a malformed upstream record terminate the recorder.  A
        // valid current joint observer emits scheduled M2/M3 decision times;
        // old records with snapshot-time semantics are excluded from Future
        // OOS rather than relaxed into the data set.
        let Ok(row) = row_from_event(event) else {
            continue;
        };
        let probability = predict_joint_probability(artifact, &row)?;
        let mut prediction = JointProbabilityOosPredictionV1 {
            event_id: format!("joint-oos:{}:{}", artifact.model_version, event.record_id),
            window_start_ms: row.window_start_ms,
            target_settlement_ms: row.target_settlement_ms,
            prediction_time_ms: now_ms,
            up_probability: probability,
            m2_up_probability: row.m2_up_probability,
            m3_up_probability: row.m3_up_probability,
            source_record_id: event.record_id.clone(),
            settlement_time_ms: None,
            actual_up: None,
            flat: false,
            hit: None,
            brier: None,
            log_loss: None,
            actionable: false,
        };
        if attach_settlement(&mut prediction, event)? {
            new_settlements += 1;
        }
        state.predictions.push(prediction);
        new_predictions += 1;
    }
    state.predictions.sort_by_key(|value| value.window_start_ms);
    let changed = state_was_new || new_predictions > 0 || new_settlements > 0;
    if changed {
        state.updated_at_ms = now_ms;
    }
    validate_state(&state)?;
    let report = build_report(&state);
    if changed {
        persist(output_dir, &state, &report)?;
    }
    Ok(JointProbabilityOosUpdateV1 {
        state,
        report,
        new_predictions,
        new_settlements,
        source_age_ms,
        source_stale_after_ms,
        latest_source_evaluation: joint.events.last().map(|event| event.evaluation.clone()),
    })
}

fn row_from_event(event: &JointShadowEventV1) -> anyhow::Result<JointProbabilityRowV1> {
    let input = &event.evaluation.input;
    let m2 = input
        .m2
        .as_ref()
        .context("complete joint event missing M2")?;
    let m3 = input
        .m3
        .as_ref()
        .context("complete joint event missing M3")?;
    let path_m2 = input
        .path_m2
        .as_ref()
        .context("complete joint event missing Path M2")?;
    let path_m3 = input
        .path_m3
        .as_ref()
        .context("complete joint event missing Path M3")?;
    let regime = match path_m3.regime {
        crate::ten_minute_path_risk_v2::VolatilityRegimeV1::Low => "low",
        crate::ten_minute_path_risk_v2::VolatilityRegimeV1::Medium => "medium",
        crate::ten_minute_path_risk_v2::VolatilityRegimeV1::High => "high",
    };
    let row = JointProbabilityRowV1 {
        schema_version: JOINT_PROBABILITY_SCHEMA_V1.into(),
        event_id: event.record_id.clone(),
        window_start_ms: input.window_start_ms,
        target_settlement_ms: input.target_settlement_ms,
        m2_observation_ms: m2.observation_time_ms,
        m3_observation_ms: m3.observation_time_ms,
        m2_up_probability: m2.up_probability,
        m3_up_probability: m3.up_probability,
        m2_upper_p80_bps: path_m2.upper_bps[1],
        m2_lower_p80_bps: path_m2.lower_bps[1],
        m2_predicted_scale_bps: path_m2.predicted_scale_bps,
        m3_upper_p80_bps: path_m3.upper_bps[1],
        m3_lower_p80_bps: path_m3.lower_bps[1],
        m3_predicted_scale_bps: path_m3.predicted_scale_bps,
        volatility_regime: regime.into(),
        actual_up: false,
        source_tier: JointProbabilitySourceTierV1::FutureOos,
        actionable: false,
    };
    row.validate()?;
    Ok(row)
}

fn attach_settlement(
    prediction: &mut JointProbabilityOosPredictionV1,
    event: &JointShadowEventV1,
) -> anyhow::Result<bool> {
    let Some(settlement) = &event.settlement else {
        return Ok(false);
    };
    prediction.settlement_time_ms = Some(settlement.settlement_time_ms);
    match settlement.outcome {
        M2LiveOutcome::Flat => prediction.flat = true,
        M2LiveOutcome::Up | M2LiveOutcome::Down => {
            let actual_up = settlement.outcome == M2LiveOutcome::Up;
            let target = f64::from(actual_up);
            prediction.actual_up = Some(actual_up);
            prediction.hit = Some((prediction.up_probability >= 0.5) == actual_up);
            prediction.brier = Some((prediction.up_probability - target).powi(2));
            prediction.log_loss = Some(binary_log_loss(prediction.up_probability, target, 1e-9));
        }
    }
    Ok(true)
}

fn build_identity(
    artifact: &JointProbabilityArtifactV1,
    joint: &JointShadowStateV1,
    now_ms: i64,
) -> anyhow::Result<JointProbabilityOosIdentityV1> {
    let artifact_sha256 = serialized_sha256_prefixed(artifact)?;
    let mut identity = JointProbabilityOosIdentityV1 {
        schema_version: JOINT_PROBABILITY_OOS_SCHEMA_V1.into(),
        artifact_sha256,
        model_version: artifact.model_version.clone(),
        trained_through_ms: artifact.trained_through_ms,
        joint_shadow_identity_sha256: joint.identity_sha256.clone(),
        created_at_ms: now_ms,
        identity_sha256: String::new(),
        actionable: false,
    };
    identity.identity_sha256 = identity_hash(&identity)?;
    Ok(identity)
}

fn identity_hash(identity: &JointProbabilityOosIdentityV1) -> anyhow::Result<String> {
    let mut unsigned = identity.clone();
    unsigned.identity_sha256.clear();
    serialized_sha256_prefixed(&unsigned)
}

fn validate_state(state: &JointProbabilityOosStateV1) -> anyhow::Result<()> {
    ensure!(
        state.schema_version == JOINT_PROBABILITY_OOS_SCHEMA_V1
            && state.identity.schema_version == JOINT_PROBABILITY_OOS_SCHEMA_V1
            && state.identity.identity_sha256 == identity_hash(&state.identity)?
            && !state.actionable
            && !state.identity.actionable,
        "invalid joint probability OOS state"
    );
    ensure!(
        state.predictions.iter().all(|value| {
            !value.actionable
                && value.target_settlement_ms == value.window_start_ms + 600_000
                && value.target_settlement_ms > state.identity.trained_through_ms
                && value.up_probability.is_finite()
                && (0.0..=1.0).contains(&value.up_probability)
        }),
        "invalid joint probability OOS prediction"
    );
    Ok(())
}

fn build_report(state: &JointProbabilityOosStateV1) -> JointProbabilityOosReportV1 {
    let scored = state
        .predictions
        .iter()
        .filter(|value| value.actual_up.is_some())
        .collect::<Vec<_>>();
    let mean = |values: Vec<f64>| {
        (!values.is_empty()).then(|| values.iter().sum::<f64>() / values.len() as f64)
    };
    let mut blockers = vec![
        "live_base_identity_not_embedded_in_historical_artifact".into(),
        "research_only_no_trade".into(),
    ];
    if scored.len() < 1_000 {
        blockers.insert(0, "future_oos_sample_below_1000".into());
    }
    JointProbabilityOosReportV1 {
        schema_version: JOINT_PROBABILITY_OOS_SCHEMA_V1.into(),
        identity_sha256: state.identity.identity_sha256.clone(),
        predictions: state.predictions.len(),
        settled: scored.len(),
        pending: state
            .predictions
            .iter()
            .filter(|value| value.settlement_time_ms.is_none())
            .count(),
        flat: state.predictions.iter().filter(|value| value.flat).count(),
        brier: mean(scored.iter().filter_map(|value| value.brier).collect()),
        log_loss: mean(scored.iter().filter_map(|value| value.log_loss).collect()),
        accuracy: mean(
            scored
                .iter()
                .filter_map(|value| value.hit.map(f64::from))
                .collect(),
        ),
        release_ready: false,
        blockers,
        actionable: false,
    }
}

fn persist(
    output_dir: &Path,
    state: &JointProbabilityOosStateV1,
    report: &JointProbabilityOosReportV1,
) -> anyhow::Result<()> {
    fs::create_dir_all(output_dir)?;
    let identity_path = output_dir.join(JOINT_PROBABILITY_OOS_IDENTITY_FILE);
    if identity_path.exists() {
        let existing: JointProbabilityOosIdentityV1 = atomic_json::read(&identity_path)?;
        ensure!(
            existing == state.identity,
            "joint probability OOS identity changed"
        );
    } else {
        atomic_json::write_pretty_durable_new(&identity_path, &state.identity)?;
    }
    let mut predictions = IdempotentCsvLedger::open(
        output_dir.join(JOINT_PROBABILITY_OOS_PREDICTIONS_FILE),
        "event_id,window_start_ms,target_settlement_ms,prediction_time_ms,up_probability,m2_up_probability,m3_up_probability,source_record_id,actionable",
        CsvHeaderPolicy::WriteIfMissing,
        "event_id",
    )?;
    let mut settlements = IdempotentCsvLedger::open(
        output_dir.join(JOINT_PROBABILITY_OOS_SETTLEMENTS_FILE),
        "event_id,settlement_time_ms,actual_up,flat,hit,brier,log_loss,actionable",
        CsvHeaderPolicy::WriteIfMissing,
        "event_id",
    )?;
    for value in &state.predictions {
        predictions.append_if_new(
            &value.event_id,
            &[
                value.event_id.clone(),
                value.window_start_ms.to_string(),
                value.target_settlement_ms.to_string(),
                value.prediction_time_ms.to_string(),
                value.up_probability.to_string(),
                value.m2_up_probability.to_string(),
                value.m3_up_probability.to_string(),
                value.source_record_id.clone(),
                "false".into(),
            ],
        )?;
        if let Some(settlement_time_ms) = value.settlement_time_ms {
            settlements.append_if_new(
                &value.event_id,
                &[
                    value.event_id.clone(),
                    settlement_time_ms.to_string(),
                    value.actual_up.map(|v| v.to_string()).unwrap_or_default(),
                    value.flat.to_string(),
                    value.hit.map(|v| v.to_string()).unwrap_or_default(),
                    value.brier.map(|v| v.to_string()).unwrap_or_default(),
                    value.log_loss.map(|v| v.to_string()).unwrap_or_default(),
                    "false".into(),
                ],
            )?;
        }
    }
    atomic_json::write_pretty_durable(&output_dir.join(JOINT_PROBABILITY_OOS_STATE_FILE), state)?;
    atomic_json::write_pretty_durable(&output_dir.join(JOINT_PROBABILITY_OOS_REPORT_FILE), report)?;
    Ok(())
}

pub fn joint_probability_oos_records(
    update: &JointProbabilityOosUpdateV1,
    now_ms: i64,
) -> Vec<(String, String)> {
    let latest = update.state.predictions.last();
    let mut records = Vec::new();
    if let Some(value) = latest {
        let direction = if value.up_probability >= 0.5 {
            "UP"
        } else {
            "DOWN"
        };
        if value.settlement_time_ms.is_none() {
            records.push((
                format!("window:{}", value.event_id),
                format!(
                    "[窗口] {}→{} | 结算倒计时={}",
                    format_time(value.window_start_ms),
                    format_time(value.target_settlement_ms),
                    countdown(value.target_settlement_ms, now_ms),
                ),
            ));
        }
        records.push((
            format!("prediction:{}", value.event_id),
            format!(
                "[联合预测] {} {:.1}% | RESEARCH ONLY · NO TRADE",
                direction,
                value.up_probability.max(1.0 - value.up_probability) * 100.0,
            ),
        ));
        if value.settlement_time_ms.is_some() {
            let actual = if value.flat {
                "FLAT"
            } else if value.actual_up == Some(true) {
                "UP"
            } else {
                "DOWN"
            };
            let result = value
                .hit
                .map(|hit| if hit { "HIT" } else { "MISS" })
                .unwrap_or("N/A");
            records.push((
                format!(
                    "settlement:{}:{}",
                    value.event_id,
                    value.settlement_time_ms.unwrap_or_default()
                ),
                format!("[结果结算] 实际={actual} | 联合={direction} | {result}"),
            ));
        }
        if value.settlement_time_ms.is_none() {
            records.push((
                format!("heartbeat:{}:{}", value.event_id, now_ms / 60_000),
                format!(
                    "[窗口] {}→{} | 结算倒计时={}",
                    format_time(value.window_start_ms),
                    format_time(value.target_settlement_ms),
                    countdown(value.target_settlement_ms, now_ms),
                ),
            ));
        }
    } else {
        if update.source_age_ms > update.source_stale_after_ms {
            records.push((
                format!("stale:{}", update.source_age_ms / 60_000),
                format!(
                    "[等待上游] 联合源已陈旧 {:.1}s | 限制 {:.1}s | 不生成概率",
                    update.source_age_ms as f64 / 1_000.0,
                    update.source_stale_after_ms as f64 / 1_000.0,
                ),
            ));
        } else {
            records.push((
                "waiting:new-complete-joint-event".into(),
                "[等待] 尚无 OOS 启动后完成的新联合事件".into(),
            ));
        }
    }
    if let Some(evaluation) = &update.latest_source_evaluation {
        if evaluation.status != InputStatusV1::Complete {
            let missing = missing_inputs(evaluation);
            records.push((
                format!(
                    "waiting-window:{}:{:?}:{}",
                    evaluation.input.window_start_ms,
                    evaluation.status,
                    now_ms / 60_000
                ),
                format!(
                    "[窗口等待] {}→{} | 状态={:?} | 缺少={} | 结算倒计时={}",
                    format_time(evaluation.input.window_start_ms),
                    format_time(evaluation.input.target_settlement_ms),
                    evaluation.status,
                    missing,
                    countdown(evaluation.input.target_settlement_ms, now_ms),
                ),
            ));
        }
    }
    records.push((
        format!(
            "quality:{}:{}:{}:{:?}:{:?}:{:?}",
            update.report.predictions,
            update.report.settled,
            update.report.pending,
            update.report.brier,
            update.report.log_loss,
            update.report.accuracy,
        ),
        format!(
            "[累计质量] 预测={} | 已结算={} | 待结算={} | Brier={} | LogLoss={} | 胜率={}",
            update.report.predictions,
            update.report.settled,
            update.report.pending,
            metric(update.report.brier),
            metric(update.report.log_loss),
            percent(update.report.accuracy),
        ),
    ));
    records
}

fn missing_inputs(evaluation: &JointEvaluationV1) -> String {
    let mut missing = Vec::new();
    if evaluation.input.m2.is_none() {
        missing.push("M2");
    }
    if evaluation.input.m3.is_none() {
        missing.push("M3");
    }
    if evaluation.input.path_m2.is_none() {
        missing.push("路径M2");
    }
    if evaluation.input.path_m3.is_none() {
        missing.push("路径M3");
    }
    if missing.is_empty() {
        "输入校验".into()
    } else {
        missing.join(",")
    }
}

pub fn render_joint_probability_oos(update: &JointProbabilityOosUpdateV1) -> String {
    joint_probability_oos_records(update, update.state.updated_at_ms)
        .into_iter()
        .map(|(_, line)| line)
        .collect::<Vec<_>>()
        .join("\n")
}

fn format_time(ms: i64) -> String {
    chrono::DateTime::from_timestamp_millis(ms)
        .map(|value| {
            value
                .with_timezone(&chrono::Local)
                .format("%H:%M:%S")
                .to_string()
        })
        .unwrap_or_else(|| ms.to_string())
}

fn countdown(target_ms: i64, now_ms: i64) -> String {
    let remaining_seconds = target_ms.saturating_sub(now_ms).max(0) / 1_000;
    format!(
        "{:02}:{:02}",
        remaining_seconds / 60,
        remaining_seconds % 60
    )
}

fn metric(value: Option<f64>) -> String {
    value
        .map(|v| format!("{v:.6}"))
        .unwrap_or_else(|| "N/A".into())
}
fn percent(value: Option<f64>) -> String {
    value
        .map(|v| format!("{:.1}%", v * 100.0))
        .unwrap_or_else(|| "N/A".into())
}
