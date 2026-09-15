use anyhow::Context;
use std::path::{Path, PathBuf};
use trading_runtime::{
    archive::{self, ArchiveOptions},
    liquidity::runtime,
};
use trading_system::{
    app,
    config::Config,
    crowd_entry,
    settlement::{SettlementMaintenance, SqliteSettlementStore, format_trace, load_trace},
    strategy::liquidity_link::StrategyLiquidityLink,
};

use super::cli::*;

pub(super) fn load_required_config(path: &str) -> anyhow::Result<Config> {
    Config::load(path).with_context(|| format!("failed to load config {path}"))
}

#[path = "dispatch/operations.rs"]
mod operations;
#[path = "dispatch/runtime.rs"]
pub(super) mod runtime_dispatch;

pub(super) async fn dispatch(command: Command) -> anyhow::Result<()> {
    match command {
        command @ (Command::CrowdEntryForecast { .. }
        | Command::Run { .. }
        | Command::Liquidity { .. }
        | Command::LiquidityServe { .. }
        | Command::TenMinutePricingSource { .. }
        | Command::PolymarketProbability { .. }
        | Command::TenMinuteM0Probability { .. }) => runtime_dispatch::dispatch(command).await?,
        Command::ArchiveGeneration { command } => operations::dispatch_archive(command)?,
        Command::SettlementTrace {
            id,
            config,
            database,
            json,
        } => operations::settlement_trace(id, config, database, json)?,
        Command::SettlementCheck {
            config,
            database,
            json,
        } => operations::settlement_check(config, database, json)?,
        Command::SettlementMaintain {
            config,
            database,
            retention_days,
            batch_size,
            compact,
        } => {
            operations::settlement_maintain(config, database, retention_days, batch_size, compact)?
        }
        Command::Trace { command } => operations::trace(command)?,
        #[cfg(test)]
        _ => unreachable!("research command must be rejected before runtime parsing"),
    }
    Ok(())
}
