use std::path::Path;

use anyhow::Context;
pub use trading_core::ten_minute_fair_value::*;

pub fn load_frozen_fair_model(path: &Path) -> anyhow::Result<FrozenTenMinuteFairModel> {
    let model: FrozenTenMinuteFairModel = trading_infra::storage::atomic_json::read(path)
        .with_context(|| format!("failed to load fair model {}", path.display()))?;
    validate_frozen_fair_model(&model)?;
    Ok(model)
}
