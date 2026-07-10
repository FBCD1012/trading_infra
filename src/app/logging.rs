use std::{fs::OpenOptions, io::Write, path::PathBuf};

use anyhow::Context;
use serde::Serialize;

use crate::{
    alert::telegram::append_liquidity_readiness_log,
    alpha::AlphaDecision,
    config::Config,
    storage::{StorageRetention, rotate_compressed_if_needed},
    types::{DataHealth, LiquidityReadinessDiagnostics, MarketDecision},
};

#[derive(Debug, Serialize)]
struct AlphaShadowLogRecord<'a> {
    ts: i64,
    scan_minute: u32,
    data_health: DataHealth,
    grade: crate::types::MarketGrade,
    score: u32,
    alpha: &'a AlphaDecision,
}

pub(super) fn append_alpha_shadow_log(
    config: &Config,
    path: PathBuf,
    decision: &MarketDecision,
) -> anyhow::Result<()> {
    let Some(alpha) = decision.alpha_decision.as_ref() else {
        return Ok(());
    };
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .with_context(|| format!("failed to create {}", parent.display()))?;
    }
    rotate_managed_log(config, &path)?;
    let record = AlphaShadowLogRecord {
        ts: decision.ts,
        scan_minute: decision.scan_minute,
        data_health: decision.data_health,
        grade: decision.grade,
        score: decision.score,
        alpha,
    };
    let mut file = OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
        .with_context(|| format!("failed to open {}", path.display()))?;
    let line = serde_json::to_string(&record)?;
    writeln!(file, "{line}")?;
    Ok(())
}

pub(super) fn join_text(values: &[String]) -> String {
    if values.is_empty() {
        "-".to_string()
    } else {
        values.join(" | ")
    }
}

pub(super) fn to_json_string<T: Serialize + ?Sized>(value: &T) -> String {
    serde_json::to_string(value)
        .unwrap_or_else(|err| format!("{{\"serialization_error\":\"{err}\"}}"))
}

pub(super) fn env_flag_enabled(name: &str) -> bool {
    std::env::var(name)
        .map(|value| {
            matches!(
                value.trim().to_ascii_lowercase().as_str(),
                "1" | "true" | "yes" | "on"
            )
        })
        .unwrap_or(false)
}

pub(super) fn should_write_decision_log(config: &Config) -> bool {
    !env_flag_enabled("DISABLE_DECISION_LOG") && !config.alert.decision_log_path.trim().is_empty()
}

pub(super) fn should_write_liquidity_readiness_log(config: &Config) -> bool {
    !env_flag_enabled("DISABLE_LIQUIDITY_READINESS_LOG")
        && !config.alert.liquidity_readiness_log_path.trim().is_empty()
}

pub(super) fn should_write_alpha_shadow_log(config: &Config) -> bool {
    !env_flag_enabled("DISABLE_ALPHA_SHADOW_LOG")
        && !config.alert.alpha_shadow_log_path.trim().is_empty()
}

pub(super) fn append_liquidity_readiness_log_if_enabled(
    config: &Config,
    diagnostics: &LiquidityReadinessDiagnostics,
) -> anyhow::Result<()> {
    if should_write_liquidity_readiness_log(config) {
        let path = PathBuf::from(&config.alert.liquidity_readiness_log_path);
        rotate_managed_log(config, &path)?;
        append_liquidity_readiness_log(path, diagnostics)?;
    }
    Ok(())
}

fn rotate_managed_log(config: &Config, path: &std::path::Path) -> anyhow::Result<()> {
    rotate_compressed_if_needed(
        path,
        StorageRetention {
            max_file_bytes: config.storage.max_file_bytes,
            max_archives: config.storage.max_archives,
        },
    )?;
    Ok(())
}
