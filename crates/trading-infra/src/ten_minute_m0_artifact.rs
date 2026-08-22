use std::path::Path;

use anyhow::Context;
use trading_core::{
    ten_minute_m0_model::{FrozenM0ProbabilityModelV1, M0ModelKind, validate_m0_model},
    ten_minute_m0_validation::{M0ValidationStateV1, validate_m0_validation_state},
};

pub fn load_m0_model(
    path: &Path,
    expected_kind: M0ModelKind,
    expected_protocol_hash: &str,
) -> anyhow::Result<FrozenM0ProbabilityModelV1> {
    let model: FrozenM0ProbabilityModelV1 = crate::storage::atomic_json::read(path)
        .with_context(|| format!("failed to load M0 model {}", path.display()))?;
    anyhow::ensure!(
        !expected_protocol_hash.trim().is_empty(),
        "expected M0 protocol hash must be non-empty"
    );
    validate_m0_model(&model)?;
    anyhow::ensure!(
        model.model_kind == expected_kind,
        "M0 model kind does not match artifact channel"
    );
    anyhow::ensure!(
        model.protocol_hash == expected_protocol_hash,
        "M0 model protocol mismatch"
    );
    Ok(model)
}

pub fn load_m0_validation_state(
    path: &Path,
    expected_protocol_hash: &str,
) -> anyhow::Result<M0ValidationStateV1> {
    let state: M0ValidationStateV1 = crate::storage::atomic_json::read(path)
        .with_context(|| format!("failed to decode M0 validation state {}", path.display()))?;
    validate_m0_validation_state(&state, expected_protocol_hash)?;
    Ok(state)
}
