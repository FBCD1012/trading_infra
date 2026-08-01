use std::path::PathBuf;

use crate::config::Config;

pub mod client;
pub mod features;
pub mod forecast;
pub mod intensity;
pub mod recorder;
pub mod settlement;
pub mod zones;

pub async fn run(
    config: Config,
    _liquidity_url: String,
    output_dir: PathBuf,
) -> anyhow::Result<()> {
    let _layout = recorder::CrowdEntryOutputLayout::resolve(&output_dir, &config)?;
    Ok(())
}
