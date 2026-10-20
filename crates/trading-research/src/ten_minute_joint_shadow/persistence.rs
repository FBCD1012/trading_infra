use std::{fs, path::Path};

use anyhow::Context;
use trading_infra::storage::{
    atomic_json,
    managed_csv::{CsvHeaderPolicy, IdempotentCsvLedger},
};

use super::{
    validate_joint_shadow_state, JointShadowIdentityV1, JointShadowReportV1, JointShadowStateV1,
};

pub const JOINT_SHADOW_STATE_FILE: &str = "joint_shadow_state_v1.json";
pub const JOINT_SHADOW_IDENTITY_FILE: &str = "joint_shadow_identity_v1.json";
pub const JOINT_SHADOW_EVENTS_FILE: &str = "joint_shadow_events_v1.csv";
pub const JOINT_SHADOW_OPERATIONS_FILE: &str = "joint_shadow_operations_v1.csv";
pub const JOINT_SHADOW_REPORT_FILE: &str = "joint_shadow_report_v1.json";
const EVENTS_HEADER: &str =
    "record_id,window_start_ms,target_settlement_ms,evaluation_json,settlement_json,actionable";
const OPERATIONS_HEADER: &str =
    "operation_id,record_id,last_updated_at_ms,status,settled,actionable";

pub fn persist_joint_shadow_state(
    output_dir: &Path,
    state: &JointShadowStateV1,
) -> anyhow::Result<()> {
    validate_joint_shadow_state(state)?;
    fs::create_dir_all(output_dir)
        .with_context(|| format!("failed to create {}", output_dir.display()))?;
    atomic_json::write_pretty_durable(&output_dir.join(JOINT_SHADOW_STATE_FILE), state)
        .context("failed to persist joint shadow state")
}

pub fn load_joint_shadow_state(output_dir: &Path) -> anyhow::Result<JointShadowStateV1> {
    let state: JointShadowStateV1 = atomic_json::read(&output_dir.join(JOINT_SHADOW_STATE_FILE))
        .context("failed to load joint shadow state")?;
    validate_joint_shadow_state(&state)?;
    Ok(state)
}

pub fn persist_joint_shadow_artifacts(
    output_dir: &Path,
    state: &JointShadowStateV1,
    report: &JointShadowReportV1,
) -> anyhow::Result<()> {
    validate_joint_shadow_state(state)?;
    anyhow::ensure!(
        report.identity_sha256 == state.identity_sha256
            && !report.actionable
            && !report.release_ready,
        "joint shadow report identity mismatch"
    );
    fs::create_dir_all(output_dir)?;
    persist_or_validate_identity(output_dir, &state.identity)?;
    let mut events = IdempotentCsvLedger::open(
        output_dir.join(JOINT_SHADOW_EVENTS_FILE),
        EVENTS_HEADER,
        CsvHeaderPolicy::WriteIfMissing,
        "record_id",
    )?;
    let mut operations = IdempotentCsvLedger::open(
        output_dir.join(JOINT_SHADOW_OPERATIONS_FILE),
        OPERATIONS_HEADER,
        CsvHeaderPolicy::WriteIfMissing,
        "operation_id",
    )?;
    for event in &state.events {
        let operation_id = format!(
            "{}:{}:{}:{}",
            event.record_id,
            event.last_updated_at_ms,
            format!("{:?}", event.evaluation.status).to_lowercase(),
            event.settlement.is_some()
        );
        operations.append_if_new(
            &operation_id,
            &[
                operation_id.clone(),
                event.record_id.clone(),
                event.last_updated_at_ms.to_string(),
                format!("{:?}", event.evaluation.status).to_lowercase(),
                event.settlement.is_some().to_string(),
                "false".into(),
            ],
        )?;
        if let Some(settlement) = &event.settlement {
            events.append_if_new(
                &event.record_id,
                &[
                    event.record_id.clone(),
                    event.evaluation.input.window_start_ms.to_string(),
                    event.evaluation.input.target_settlement_ms.to_string(),
                    serde_json::to_string(&event.evaluation)?,
                    serde_json::to_string(settlement)?,
                    "false".into(),
                ],
            )?;
        }
    }
    persist_joint_shadow_state(output_dir, state)?;
    atomic_json::write_pretty_durable(&output_dir.join(JOINT_SHADOW_REPORT_FILE), report)?;
    Ok(())
}

fn persist_or_validate_identity(
    output_dir: &Path,
    identity: &JointShadowIdentityV1,
) -> anyhow::Result<()> {
    let path = output_dir.join(JOINT_SHADOW_IDENTITY_FILE);
    if path.exists() {
        let existing: JointShadowIdentityV1 = atomic_json::read(&path)?;
        anyhow::ensure!(existing == *identity, "joint shadow identity changed");
    } else {
        atomic_json::write_pretty_durable_new(&path, identity)?;
    }
    Ok(())
}
