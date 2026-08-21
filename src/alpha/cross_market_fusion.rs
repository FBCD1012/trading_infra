use std::path::Path;

use anyhow::Context;

pub use trading_core::cross_market_fusion::*;

pub fn load_frozen_cross_market_fusion_model(
    path: &Path,
) -> anyhow::Result<FrozenCrossMarketFusionModelV1> {
    let model: FrozenCrossMarketFusionModelV1 = trading_infra::storage::atomic_json::read(path)
        .with_context(|| format!("failed to load fusion model {}", path.display()))?;
    model.validate()?;
    Ok(model)
}
