use std::path::PathBuf;

use crate::config::Config;

pub(crate) mod recorder;

pub async fn run(
    config: Config,
    _liquidity_url: String,
    output_dir: PathBuf,
) -> anyhow::Result<()> {
    let _layout = recorder::CrowdEntryOutputLayout::resolve(&output_dir, &config)?;
    Ok(())
}
