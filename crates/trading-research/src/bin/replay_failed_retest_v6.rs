use anyhow::{Context, Result, ensure};
use clap::Parser;
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File},
    io::{self, BufRead, BufReader, Read, Write},
    path::{Path, PathBuf},
};
use trading_infra::{
    agg_trade_compact::{AGG_TRADE_EVIDENCE_HEADER_V1, parse_agg_trade_evidence_csv_line},
    observability::{
        HealthState, ModuleDescriptor, ModuleKind, ObservabilityLayer, init_process_observability,
    },
    storage::atomic_json,
};
use trading_research::{
    failed_retest_oos::{
        FAILED_RETEST_EPISODE_SCHEMA_V1, FAILED_RETEST_EVENT_SEED_PROTOCOL_V1,
        FAILED_RETEST_OOS_PROTOCOL_V6, FailedRetestEpisodeV1, FailedRetestHistoricalReplayEngineV1,
        FailedRetestHistoricalReplayManifestV1, FailedRetestLedgerV1, FailedRetestOosIdentityV1,
        FailedRetestThresholdsV1, build_failed_retest_report,
    },
    raw_joint_model::sha,
    shock_response::TradeEvent,
};

const INPUT_LEAD_MS: i64 = 60_000;
const OUTPUT_TAIL_MS: i64 = 660_000;

#[derive(Parser)]
#[command(about = "Replay exact local aggTrades through Failed-Retest V6; historical only")]
struct Args {
    #[arg(long)]
    trades_csv: PathBuf,
    #[arg(long)]
    source_v5_dir: PathBuf,
    #[arg(long)]
    thresholds: PathBuf,
    #[arg(long)]
    artifact: PathBuf,
    #[arg(long)]
    output_dir: PathBuf,
}

fn read_jsonl_snapshot<T: serde::de::DeserializeOwned>(path: &Path) -> Result<Vec<T>> {
    let snapshot_bytes = fs::metadata(path)?.len();
    let mut reader = BufReader::new(File::open(path)?.take(snapshot_bytes));
    let mut rows = Vec::new();
    let mut line = String::new();
    loop {
        line.clear();
        let bytes = reader.read_line(&mut line)?;
        if bytes == 0 {
            break;
        }
        if !line.ends_with('\n') {
            break;
        }
        rows.push(serde_json::from_str(line.trim_end())?);
    }
    Ok(rows)
}

fn source_range(source_v5_dir: &Path) -> Result<(i64, i64)> {
    let episodes: Vec<FailedRetestEpisodeV1> =
        read_jsonl_snapshot(&source_v5_dir.join("episodes.jsonl"))?;
    let first = episodes
        .iter()
        .map(|episode| episode.identity.source_cutoff_ms)
        .min()
        .context("V5 source has no episodes")?;
    let last = episodes
        .iter()
        .map(|episode| episode.identity.source_cutoff_ms)
        .max()
        .context("V5 source has no episodes")?;
    Ok((
        first.saturating_sub(INPUT_LEAD_MS),
        last.saturating_add(OUTPUT_TAIL_MS),
    ))
}

fn replay(args: &Args) -> Result<()> {
    ensure!(
        !args.output_dir.exists(),
        "historical V6 output exists; use a new immutable output directory"
    );
    let thresholds: FailedRetestThresholdsV1 = atomic_json::read(&args.thresholds)?;
    thresholds.validate()?;
    let thresholds_sha256 = sha(&args.thresholds)?;
    let candidate_sha256 = sha(&args.artifact)?;
    let build_sha = format!(
        "{:x}",
        Sha256::digest(include_bytes!("../failed_retest_oos.rs"))
    );
    let (range_start_ms, range_end_ms) = source_range(&args.source_v5_dir)?;
    let source_snapshot_bytes = fs::metadata(&args.trades_csv)?.len();
    let file = File::open(&args.trades_csv)?;
    let mut reader = BufReader::with_capacity(1024 * 1024, file.take(source_snapshot_bytes));
    let mut header = String::new();
    reader.read_line(&mut header)?;
    ensure!(
        header.trim_end() == AGG_TRADE_EVIDENCE_HEADER_V1,
        "aggTrade evidence header mismatch"
    );
    let mut engine = FailedRetestHistoricalReplayEngineV1::new(
        thresholds,
        thresholds_sha256.clone(),
        build_sha.clone(),
    )?;
    let mut first_time_ms = None;
    let mut last_time_ms = None;
    let mut rows_read = 0_u64;
    let mut selected_rows = 0_u64;
    let mut line = String::new();
    loop {
        line.clear();
        let bytes = reader.read_line(&mut line)?;
        if bytes == 0 {
            break;
        }
        if !line.ends_with('\n') {
            break;
        }
        rows_read = rows_read.saturating_add(1);
        let row = parse_agg_trade_evidence_csv_line(line.trim_end())?;
        if row.trade_time_ms < range_start_ms {
            continue;
        }
        if row.trade_time_ms > range_end_ms {
            break;
        }
        ensure!(row.symbol == "BTCUSDT", "unexpected aggTrade symbol");
        let aggregate_id = row
            .aggregate_trade_id
            .context("aggTrade evidence missing aggregate ID")?;
        first_time_ms.get_or_insert(row.trade_time_ms);
        last_time_ms = Some(row.trade_time_ms);
        selected_rows = selected_rows.saturating_add(1);
        engine.ingest(TradeEvent {
            aggregate_id,
            time_ms: row.trade_time_ms,
            price: row.price,
            quantity: row.quantity,
            buyer_maker: row.is_buyer_maker,
        })?;
    }
    let first_time_ms = first_time_ms.context("no exact trades in requested V5 range")?;
    let last_time_ms = last_time_ms.context("no exact trades in requested V5 range")?;
    let replayed = engine.finish(last_time_ms)?;

    let parent = args
        .output_dir
        .parent()
        .context("historical output has no parent")?;
    fs::create_dir_all(parent)?;
    let name = args
        .output_dir
        .file_name()
        .and_then(|name| name.to_str())
        .context("invalid historical output name")?;
    let staging = parent.join(format!(".{name}.staging-{}", std::process::id()));
    ensure!(
        !staging.exists(),
        "historical replay staging directory exists"
    );
    fs::create_dir_all(&staging)?;
    let identity = FailedRetestOosIdentityV1 {
        schema_version: FAILED_RETEST_OOS_PROTOCOL_V6.into(),
        seed_protocol: FAILED_RETEST_EVENT_SEED_PROTOCOL_V1.into(),
        episode_protocol: FAILED_RETEST_EPISODE_SCHEMA_V1.into(),
        checkpoint_protocol: "failed_retest_checkpoint.v1".into(),
        settlement_protocol: "failed_retest_settlement.v1".into(),
        thresholds_sha256: thresholds_sha256.clone(),
        source_candidate_sha256: candidate_sha256,
        build_sha: build_sha.clone(),
        actionable: false,
    };
    let mut ledger = FailedRetestLedgerV1::open(&staging, &identity)?;
    for episode in &replayed.episodes {
        ledger.append_episode(episode)?;
    }
    for checkpoint in &replayed.checkpoints {
        ledger.append_checkpoint(checkpoint)?;
    }
    for settlement in &replayed.settlements {
        ledger.append_settlement(settlement)?;
    }
    for rejection in &replayed.rejections {
        ledger.append_rejection(rejection)?;
    }
    let report = build_failed_retest_report(
        &replayed.episodes,
        &replayed.checkpoints,
        &replayed.settlements,
        &replayed.rejections,
        0,
    );
    atomic_json::write_pretty(&staging.join("report.json"), &report)?;
    let manifest = FailedRetestHistoricalReplayManifestV1 {
        schema_version: "failed_retest_historical_replay_manifest.v1".into(),
        source_tier: "exact_local_agg_trade_replay".into(),
        source_path: args.trades_csv.display().to_string(),
        source_snapshot_bytes,
        source_first_time_ms: first_time_ms,
        source_last_time_ms: last_time_ms,
        replayed_at_ms: chrono::Utc::now().timestamp_millis(),
        thresholds_sha256,
        build_sha,
        future_oos: false,
        actionable: false,
    };
    manifest.validate()?;
    atomic_json::write_pretty(&staging.join("historical_replay_manifest.json"), &manifest)?;
    fs::rename(&staging, &args.output_dir)?;
    writeln!(
        io::stdout(),
        "[完成] V6历史重算 · 读取行{} · 精确成交{} · 事件{} · 已结算事件{} · 独立10m{} · Future OOS=否",
        rows_read,
        selected_rows,
        report.episode_rows,
        report.settled_episodes,
        report.non_overlapping_ten_minute_settled_episodes
    )?;
    Ok(())
}

fn main() -> Result<()> {
    let args = Args::parse();
    let obs = init_process_observability("failed-retest-v6-history-replay")?;
    let module = obs.module(ModuleDescriptor::new(
        "failed-retest-v6-history-replay",
        ObservabilityLayer::Research,
        FAILED_RETEST_OOS_PROTOCOL_V6,
        ModuleKind::ResearchTask,
    ));
    module.health(
        HealthState::Starting,
        "historical exact-trade replay starting",
    );
    match replay(&args) {
        Ok(()) => {
            module.health(
                HealthState::Stopped,
                "historical exact-trade replay complete",
            );
            Ok(())
        }
        Err(error) => {
            module.health(
                HealthState::Unavailable,
                format!("historical exact-trade replay failed: {error:#}"),
            );
            Err(error)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn source_range_adds_causal_lead_and_settlement_tail() {
        let root = std::env::temp_dir().join(format!(
            "failed-retest-v6-source-range-{}",
            std::process::id()
        ));
        fs::create_dir_all(&root).unwrap();
        let episode = serde_json::json!({
            "identity": {
                "schema_version": "failed_retest_episode.v1",
                "episode_id": "event-1",
                "symbol": "BTCUSDT",
                "source_observation_id": "source-1",
                "source_cutoff_ms": 1_000_000,
                "source_first_trade_id": 1,
                "source_last_trade_id": 2,
                "feature_protocol": "failed_retest_features.v1",
                "thresholds_sha256": "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
                "build_sha": "old"
            },
            "pressure_side": "BUY",
            "impacted_side": "ASK",
            "recovery_direction": "DOWN",
            "state": "INITIAL_SHOCK",
            "state_history": [],
            "actionable": false
        });
        fs::write(root.join("episodes.jsonl"), format!("{episode}\n")).unwrap();
        assert_eq!(
            source_range(&root).unwrap(),
            (1_000_000 - INPUT_LEAD_MS, 1_000_000 + OUTPUT_TAIL_MS)
        );
        fs::remove_dir_all(root).unwrap();
    }
}
