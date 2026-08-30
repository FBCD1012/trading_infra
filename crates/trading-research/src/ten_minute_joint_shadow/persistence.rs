use std::{fs, path::Path};

use anyhow::Context;
use trading_infra::storage::atomic_json;

use super::{JointShadowStateV1, validate_joint_shadow_state};

pub const JOINT_SHADOW_STATE_FILE: &str = "joint_shadow_state_v1.json";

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
