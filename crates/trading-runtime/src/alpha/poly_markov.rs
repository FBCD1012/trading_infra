use std::path::Path;

use anyhow::Context;

pub use trading_core::poly_markov::*;

pub fn load_frozen_poly_markov_model(path: &Path) -> anyhow::Result<FrozenPolyMarkovModelV1> {
    let model: FrozenPolyMarkovModelV1 = trading_infra::storage::atomic_json::read(path)
        .with_context(|| format!("failed to load Poly Markov model {}", path.display()))?;
    model.validate()?;
    Ok(model)
}
