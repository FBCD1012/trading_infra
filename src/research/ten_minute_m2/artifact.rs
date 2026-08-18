use std::{fs, path::Path};

use anyhow::{Context, ensure};

use super::{
    FrozenM2ProbabilityModel, M2_DATASET_SCHEMA_VERSION, M2_MODEL_SCHEMA_VERSION, M2Dataset,
    M2ModelState, validate_m2_model,
};

pub fn persist_m2_dataset_atomic(path: &Path, dataset: &M2Dataset) -> anyhow::Result<()> {
    validate_m2_dataset(dataset)?;
    trading_infra::storage::atomic_json::write_pretty_durable(path, dataset)
}

pub fn load_m2_dataset(path: &Path) -> anyhow::Result<M2Dataset> {
    let bytes = fs::read(path).with_context(|| format!("failed to read {}", path.display()))?;
    let dataset: M2Dataset = serde_json::from_slice(&bytes)
        .with_context(|| format!("invalid M2 dataset {}", path.display()))?;
    validate_m2_dataset(&dataset)?;
    Ok(dataset)
}

pub fn persist_m2_model_atomic(
    path: &Path,
    model: &FrozenM2ProbabilityModel,
) -> anyhow::Result<()> {
    validate_m2_model(model)?;
    if path.exists() {
        let existing = load_m2_model(path)?;
        ensure!(
            existing.state != M2ModelState::ValidatedResearch
                || existing.model_version == model.model_version,
            "refusing to overwrite a validated M2 research artifact"
        );
    }
    trading_infra::storage::atomic_json::write_pretty_durable(path, model)
}

pub fn load_m2_model(path: &Path) -> anyhow::Result<FrozenM2ProbabilityModel> {
    let bytes = fs::read(path).with_context(|| format!("failed to read {}", path.display()))?;
    let model: FrozenM2ProbabilityModel = serde_json::from_slice(&bytes)
        .with_context(|| format!("invalid M2 model {}", path.display()))?;
    ensure!(
        model.schema_version == M2_MODEL_SCHEMA_VERSION,
        "unsupported M2 model schema `{}`",
        model.schema_version
    );
    validate_m2_model(&model)?;
    Ok(model)
}

pub fn persist_m2_report_atomic<T: serde::Serialize>(
    path: &Path,
    report: &T,
) -> anyhow::Result<()> {
    trading_infra::storage::atomic_json::write_pretty_durable(path, report)
}

fn validate_m2_dataset(dataset: &M2Dataset) -> anyhow::Result<()> {
    ensure!(
        dataset.manifest.schema_version == M2_DATASET_SCHEMA_VERSION,
        "unsupported M2 dataset schema `{}`",
        dataset.manifest.schema_version
    );
    ensure!(
        dataset.rows.iter().all(|row| {
            row.strike_price.is_finite()
                && row.strike_price > 0.0
                && row.current_price.is_finite()
                && row.distance_to_strike_bps.is_finite()
                && row.m0_remaining_volatility_bps.is_finite()
                && row.m0_remaining_volatility_bps > 0.0
                && row.z_remaining.is_finite()
                && row
                    .price_change_60s_bps
                    .is_none_or(|value| value.is_finite())
        }),
        "M2 dataset contains an invalid row"
    );
    Ok(())
}
