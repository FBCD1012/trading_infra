use std::path::PathBuf;

use crate::config::Config;

pub async fn run(
    _config: Config,
    _liquidity_url: String,
    _output_dir: PathBuf,
) -> anyhow::Result<()> {
    Ok(())
}
