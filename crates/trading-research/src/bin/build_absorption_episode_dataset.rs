use anyhow::{Context, Result, ensure};
use clap::Parser;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File, OpenOptions},
    io::{BufRead, BufReader, BufWriter, Read, Write},
    path::{Path, PathBuf},
};
use trading_infra::{
    agg_trade_compact::{AggTradeCompactSecondV1, load_compact_range},
    depth_compact_archive::{final_partition_paths, load_compact_depth_range},
    liquidity_wall_storage::load_and_verify_wall_partition,
    observability::{
        HealthState, ModuleDescriptor, ModuleKind, ObservabilityLayer, init_process_observability,
    },
    storage::atomic_json,
};
use trading_research::absorption_episode::{
    ABSORPTION_EPISODE_SCHEMA_V1, AbsorptionEpisodeV1, AbsorptionEvidenceTier,
    AbsorptionScaleFactsV1, AbsorptionStateV1, AggTradeFactV1, AggressivePressureSide, PriceSide,
    SourceQualityV1, WallEvidenceV1, WallLifecycleFactV1, rollup_aggressive_trades,
    rollup_compact_aggressive_trades, rollup_exact_depth, select_causal_wall,
};

const HORIZONS_SECS: [u64; 8] = [1, 3, 5, 8, 13, 21, 30, 60];
const AGG_HEADER: &str = "schema_version,aggregate_trade_id,first_trade_id,last_trade_id,symbol,price,quantity,trade_time_ms,is_buyer_maker,exchange_event_time_ms,local_received_at_ms";

#[derive(Parser)]
#[command(about = "Build exact-local absorption episodes without changing live collection")]
struct Args {
    #[arg(long, default_value = "BTCUSDT")]
    symbol: String,
    #[arg(long)]
    start_ms: i64,
    #[arg(long)]
    end_ms: i64,
    #[arg(long, default_value_t = 1)]
    stride_secs: u64,
    #[arg(long, default_value = "logs/agg_trade_evidence_v1.csv")]
    agg_trade_path: PathBuf,
    #[arg(
        long,
        default_value = "artifacts/research_streams/agg_trade_compact_v1"
    )]
    agg_trade_compact_root: PathBuf,
    #[arg(long, default_value = "artifacts/research_streams/depth_compact_v1")]
    depth_compact_root: PathBuf,
    #[arg(long, default_value = "logs/liquidity_wall_v2/wall_lifecycle")]
    wall_lifecycle_root: PathBuf,
    #[arg(long)]
    output_dir: PathBuf,
    #[arg(long, default_value_t = 0.1)]
    minimum_execution_qty: f64,
    #[arg(long, default_value_t = 5_000)]
    wall_maximum_age_ms: i64,
}

enum AggSource {
    Compact(Vec<AggTradeCompactSecondV1>),
    Raw(Vec<AggTradeFactV1>),
}

impl AggSource {
    fn rollup(
        &self,
        cutoff_ms: i64,
        horizon_secs: u64,
    ) -> Option<trading_research::absorption_episode::AggTradeRollupV1> {
        match self {
            Self::Compact(rows) => rollup_compact_aggressive_trades(rows, cutoff_ms, horizon_secs),
            Self::Raw(rows) => rollup_aggressive_trades(rows, cutoff_ms, horizon_secs),
        }
    }
}

fn parse_optional_u64(value: &str) -> Result<Option<u64>> {
    if value.is_empty() {
        Ok(None)
    } else {
        Ok(Some(value.parse()?))
    }
}

fn parse_agg_trade_line(line: &str) -> Result<AggTradeFactV1> {
    let fields = line.split(',').collect::<Vec<_>>();
    ensure!(fields.len() == 11, "invalid aggTrade evidence field count");
    ensure!(
        fields[0] == "agg_trade_evidence.v1",
        "unsupported aggTrade evidence schema"
    );
    Ok(AggTradeFactV1 {
        aggregate_trade_id: parse_optional_u64(fields[1])?,
        symbol: fields[4].to_string(),
        price: fields[5].parse()?,
        quantity: fields[6].parse()?,
        trade_time_ms: fields[7].parse()?,
        is_buyer_maker: fields[8].parse()?,
        exchange_event_time_ms: fields[9].parse()?,
        local_received_at_ms: fields[10].parse()?,
    })
}

fn number(observation: &Value, name: &str) -> Result<f64> {
    observation
        .get(name)
        .and_then(Value::as_f64)
        .with_context(|| format!("wall observation missing {name}"))
}

fn boolean(observation: &Value, name: &str) -> Result<bool> {
    observation
        .get(name)
        .and_then(Value::as_bool)
        .with_context(|| format!("wall observation missing {name}"))
}

fn parse_wall_payload(observed_at_ms: i64, payload: &str) -> Result<WallLifecycleFactV1> {
    let root: Value = serde_json::from_str(payload)?;
    let observation = root
        .get("observation")
        .and_then(Value::as_object)
        .context("wall lifecycle payload missing observation")?;
    let side = match observation.get("side").and_then(Value::as_str) {
        Some("Above") => PriceSide::Ask,
        Some("Below") => PriceSide::Bid,
        other => anyhow::bail!("unsupported wall side {other:?}"),
    };
    let observation = Value::Object(observation.clone());
    Ok(WallLifecycleFactV1 {
        wall_id: observation
            .get("wall_id")
            .and_then(Value::as_str)
            .context("wall observation missing wall_id")?
            .to_string(),
        observed_at_ms,
        side,
        current_state: root
            .get("current_state")
            .and_then(Value::as_str)
            .or_else(|| observation.get("state").and_then(Value::as_str))
            .unwrap_or("unknown")
            .to_string(),
        current_distance_bps: number(&observation, "current_distance_bps")?,
        current_notional_usdt: number(&observation, "current_notional_usdt")?,
        refilled_quantity: number(&observation, "refilled_quantity")?,
        matched_trade_quantity: number(&observation, "matched_trade_quantity")?,
        estimated_cancelled_quantity: number(&observation, "estimated_cancelled_quantity")?,
        sources_fresh: boolean(&observation, "sources_fresh")?,
        depth_sequence_continuous: boolean(&observation, "depth_sequence_continuous")?,
    })
}

fn load_agg_trades(
    path: &Path,
    symbol: &str,
    start_ms: i64,
    end_ms: i64,
) -> Result<(Vec<AggTradeFactV1>, String)> {
    let mut reader = BufReader::new(File::open(path)?);
    let mut digest = Sha256::new();
    let mut line = String::new();
    ensure!(
        reader.read_line(&mut line)? > 0,
        "aggTrade evidence is empty"
    );
    digest.update(line.as_bytes());
    ensure!(
        line.trim_end() == AGG_HEADER,
        "aggTrade evidence header mismatch"
    );
    let mut rows = Vec::new();
    loop {
        line.clear();
        if reader.read_line(&mut line)? == 0 {
            break;
        }
        digest.update(line.as_bytes());
        let row = parse_agg_trade_line(line.trim_end())?;
        if row.symbol == symbol
            && row.exchange_event_time_ms >= start_ms
            && row.exchange_event_time_ms <= end_ms
        {
            rows.push(row);
        }
    }
    rows.sort_by_key(|row| (row.exchange_event_time_ms, row.aggregate_trade_id));
    Ok((rows, format!("{:x}", digest.finalize())))
}

fn used_depth_manifests(root: &Path, start_ms: i64, end_ms: i64) -> Result<Vec<PathBuf>> {
    ensure!(start_ms < end_ms, "invalid depth manifest range");
    let hour_ms = 3_600_000_i64;
    let mut hour = start_ms.div_euclid(hour_ms) * hour_ms;
    let last_hour = end_ms.saturating_sub(1).div_euclid(hour_ms) * hour_ms;
    let mut paths = Vec::new();
    loop {
        let (_, manifest) = final_partition_paths(root, hour);
        if manifest.is_file() {
            paths.push(manifest);
        }
        if hour == last_hour {
            break;
        }
        hour = hour.checked_add(hour_ms).context("depth hour overflow")?;
    }
    Ok(paths)
}

fn collect_files(root: &Path, suffix: &str, output: &mut Vec<PathBuf>) -> Result<()> {
    if !root.exists() {
        return Ok(());
    }
    for entry in fs::read_dir(root)? {
        let path = entry?.path();
        if path.is_dir() {
            collect_files(&path, suffix, output)?;
        } else if path.to_string_lossy().ends_with(suffix) {
            output.push(path);
        }
    }
    Ok(())
}

fn wall_data_path(manifest_path: &Path) -> Result<PathBuf> {
    let name = manifest_path
        .file_name()
        .and_then(|value| value.to_str())
        .context("invalid wall manifest name")?;
    let stem = name
        .strip_suffix(".manifest.json")
        .context("invalid wall manifest suffix")?;
    Ok(manifest_path.with_file_name(format!("{stem}.csv.gz")))
}

fn load_walls(
    root: &Path,
    symbol: &str,
    start_ms: i64,
    end_ms: i64,
) -> Result<(Vec<WallLifecycleFactV1>, Vec<PathBuf>, u64)> {
    let mut manifests = Vec::new();
    collect_files(root, ".manifest.json", &mut manifests)?;
    manifests.sort();
    let mut walls = Vec::new();
    let mut used = Vec::new();
    let mut missing_data_partitions = 0_u64;
    for manifest_path in manifests {
        let manifest_value: Value = serde_json::from_slice(&fs::read(&manifest_path)?)?;
        if manifest_value.get("stream_name").and_then(Value::as_str) != Some("wall_lifecycle")
            || manifest_value.get("symbol").and_then(Value::as_str) != Some(symbol)
        {
            continue;
        }
        let first = manifest_value
            .get("first_observed_at_ms")
            .and_then(Value::as_i64)
            .unwrap_or(i64::MAX);
        let last = manifest_value
            .get("last_observed_at_ms")
            .and_then(Value::as_i64)
            .unwrap_or(i64::MIN);
        if last < start_ms || first > end_ms {
            continue;
        }
        let data_path = wall_data_path(&manifest_path)?;
        if !data_path.is_file() {
            missing_data_partitions = missing_data_partitions.saturating_add(1);
            used.push(manifest_path);
            continue;
        }
        let (_, rows) = load_and_verify_wall_partition(&data_path, &manifest_path)?;
        for row in rows {
            if row.observed_at_ms >= start_ms && row.observed_at_ms <= end_ms {
                walls.push(parse_wall_payload(row.observed_at_ms, &row.payload_json)?);
            }
        }
        used.push(manifest_path);
    }
    walls.sort_by_key(|row| row.observed_at_ms);
    Ok((walls, used, missing_data_partitions))
}

fn sha256_file(path: &Path) -> Result<String> {
    let mut file = File::open(path)?;
    let mut digest = Sha256::new();
    let mut buffer = [0_u8; 1024 * 1024];
    loop {
        let count = file.read(&mut buffer)?;
        if count == 0 {
            break;
        }
        digest.update(&buffer[..count]);
    }
    Ok(format!("{:x}", digest.finalize()))
}

fn sha256_files(paths: &[PathBuf]) -> Result<String> {
    let mut paths = paths.to_vec();
    paths.sort();
    let mut digest = Sha256::new();
    for path in paths {
        digest.update(path.to_string_lossy().as_bytes());
        digest.update(fs::read(path)?);
    }
    Ok(format!("{:x}", digest.finalize()))
}

fn main() -> Result<()> {
    let args = Args::parse();
    let obs = init_process_observability("build-absorption-episode-dataset")?;
    let module = obs.module(ModuleDescriptor::new(
        "build-absorption-episode-dataset",
        ObservabilityLayer::Research,
        ABSORPTION_EPISODE_SCHEMA_V1,
        ModuleKind::ResearchTask,
    ));
    module.started();
    ensure!(
        args.start_ms < args.end_ms,
        "start_ms must be before end_ms"
    );
    ensure!(args.stride_secs > 0, "stride_secs must be positive");
    ensure!(
        !args.output_dir.exists(),
        "immutable output directory already exists"
    );
    let history_start = args.start_ms.saturating_sub(60_000);
    let compact = load_compact_range(
        &args.agg_trade_compact_root,
        &args.symbol,
        history_start,
        args.end_ms,
    )
    .ok();
    let (agg_source, agg_sha, agg_source_name) = if let Some(range) = compact {
        (
            AggSource::Compact(range.rows),
            format!(
                "{:x}",
                Sha256::digest(serde_json::to_vec(&range.manifests)?)
            ),
            "AGG_TRADE_COMPACT_HOURLY",
        )
    } else {
        let (rows, hash) = load_agg_trades(
            &args.agg_trade_path,
            &args.symbol,
            history_start,
            args.end_ms,
        )?;
        (AggSource::Raw(rows), hash, "AGG_TRADE_RAW_CSV")
    };
    let depth = load_compact_depth_range(
        &args.depth_compact_root,
        &args.symbol,
        history_start,
        args.end_ms.saturating_add(1),
    )?;
    ensure!(
        depth.coverage.staging_partitions == 0,
        "immutable dataset cannot consume active compact staging partitions"
    );
    let (walls, wall_manifests, missing_wall_data_partitions) = load_walls(
        &args.wall_lifecycle_root,
        &args.symbol,
        history_start.saturating_sub(args.wall_maximum_age_ms),
        args.end_ms,
    )?;
    let depth_manifests = used_depth_manifests(
        &args.depth_compact_root,
        history_start,
        args.end_ms.saturating_add(1),
    )?;
    let depth_sha = sha256_files(&depth_manifests)?;
    let wall_sha = sha256_files(&wall_manifests)?;
    let source_sha256 = vec![agg_sha.clone(), depth_sha.clone(), wall_sha.clone()];

    fs::create_dir_all(&args.output_dir)?;
    let dataset_path = args.output_dir.join("dataset.jsonl");
    let mut output = BufWriter::new(
        OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&dataset_path)?,
    );
    let stride_ms = i64::try_from(args.stride_secs)?
        .checked_mul(1_000)
        .context("stride overflow")?;
    let mut cutoff = args.start_ms;
    let mut emitted = 0_u64;
    let mut rejected = 0_u64;
    while cutoff <= args.end_ms {
        let Some(base) = agg_source.rollup(cutoff, 5) else {
            cutoff = cutoff.saturating_add(stride_ms);
            continue;
        };
        let impacted_side = match base.pressure_side {
            AggressivePressureSide::Buy => PriceSide::Ask,
            AggressivePressureSide::Sell => PriceSide::Bid,
        };
        let depth_left = depth
            .rows
            .partition_point(|row| row.bucket_end_ms < cutoff.saturating_sub(60_000));
        let depth_right = depth
            .rows
            .partition_point(|row| row.bucket_end_ms <= cutoff);
        let depth_window = &depth.rows[depth_left..depth_right];
        let mut scales = Vec::new();
        let mut rejection_reasons = Vec::new();
        let mut quality_flags = Vec::new();
        let mut primary_depth_complete = false;
        let primary_trade_continuous = base.source_continuous;
        if !primary_trade_continuous {
            rejection_reasons.push("AGG_TRADE_ID_GAP_5S".into());
            quality_flags.push("AGG_TRADE_ID_GAP_5S".into());
        }
        for horizon_secs in HORIZONS_SECS {
            let trade = agg_source.rollup(cutoff, horizon_secs);
            if trade.as_ref().is_some_and(|row| !row.source_continuous) {
                let reason = format!("AGG_TRADE_ID_GAP_{horizon_secs}S");
                if !quality_flags.contains(&reason) {
                    quality_flags.push(reason);
                }
            }
            let exact_depth = rollup_exact_depth(
                base.pressure_side,
                depth_window,
                cutoff,
                horizon_secs,
                args.minimum_execution_qty,
            );
            let scale_complete = exact_depth
                .as_ref()
                .is_some_and(|row| row.covered_seconds == horizon_secs && row.admissible);
            if horizon_secs == 5 {
                primary_depth_complete = scale_complete;
            }
            if !scale_complete {
                let reason = format!("DEPTH_COVERAGE_INCOMPLETE_{horizon_secs}S");
                quality_flags.push(reason.clone());
                if horizon_secs == 5 {
                    rejection_reasons.push(reason);
                }
            }
            if let Some(row) = &exact_depth {
                for reason in &row.rejection_reasons {
                    let reason = format!("{reason}_{horizon_secs}S");
                    if !quality_flags.contains(&reason) {
                        quality_flags.push(reason.clone());
                    }
                    if horizon_secs == 5 && !rejection_reasons.contains(&reason) {
                        rejection_reasons.push(reason);
                    }
                }
            }
            scales.push(AbsorptionScaleFactsV1 {
                horizon_secs,
                aggressive_buy_qty: trade.as_ref().map_or(0.0, |row| row.aggressive_buy_qty),
                aggressive_sell_qty: trade.as_ref().map_or(0.0, |row| row.aggressive_sell_qty),
                aggressive_buy_quote: trade.as_ref().map_or(0.0, |row| row.aggressive_buy_quote),
                aggressive_sell_quote: trade.as_ref().map_or(0.0, |row| row.aggressive_sell_quote),
                trade_count: trade.as_ref().map_or(0, |row| row.trade_count),
                impacted_depth: exact_depth
                    .filter(|row| row.covered_seconds == horizon_secs && row.admissible)
                    .map(|row| row.facts),
                aligned_displacement_bps: trade.as_ref().map(|row| match base.pressure_side {
                    AggressivePressureSide::Buy => row.displacement_bps,
                    AggressivePressureSide::Sell => -row.displacement_bps,
                }),
                path_length_bps: trade.map(|row| row.path_length_bps),
            });
        }
        let wall = select_causal_wall(&walls, impacted_side, cutoff, args.wall_maximum_age_ms);
        if wall.is_none() {
            quality_flags.push("WALL_EVIDENCE_MISSING".into());
        }
        if wall.as_ref().is_some_and(|row| !row.sources_fresh) {
            quality_flags.push("WALL_SOURCE_STALE".into());
        }
        if wall
            .as_ref()
            .is_some_and(|row| !row.depth_sequence_continuous)
        {
            quality_flags.push("WALL_DEPTH_SEQUENCE_GAP".into());
        }
        let admissible = rejection_reasons.is_empty();
        let source_fresh = scales
            .iter()
            .find(|row| row.horizon_secs == 1)
            .is_some_and(|row| row.impacted_depth.is_some());
        rejected += u64::from(!admissible);
        let wall = wall.map(|row| WallEvidenceV1 {
            wall_id: row.wall_id,
            observed_at_ms: row.observed_at_ms,
            current_state: row.current_state,
            current_notional_usdt: row.current_notional_usdt,
            refilled_quantity: row.refilled_quantity,
            matched_trade_quantity: row.matched_trade_quantity,
            estimated_cancelled_quantity: row.estimated_cancelled_quantity,
            sources_fresh: row.sources_fresh,
            depth_sequence_continuous: row.depth_sequence_continuous,
        });
        let episode = AbsorptionEpisodeV1 {
            schema_version: ABSORPTION_EPISODE_SCHEMA_V1.into(),
            episode_id: format!(
                "{}:{}:{}",
                args.symbol,
                cutoff,
                match base.pressure_side {
                    AggressivePressureSide::Buy => "BUY",
                    AggressivePressureSide::Sell => "SELL",
                }
            ),
            symbol: args.symbol.clone(),
            cutoff_ms: cutoff,
            pressure_side: base.pressure_side,
            impacted_side,
            evidence_tier: AbsorptionEvidenceTier::ExactLocal,
            state: AbsorptionStateV1::Unconfirmed,
            scales,
            wall,
            quality: SourceQualityV1 {
                depth_sequence_continuous: primary_depth_complete,
                trade_frontier_complete: primary_depth_complete && primary_trade_continuous,
                source_fresh,
                late_source_rows: 0,
                dropped_source_rows: 0,
                flags: quality_flags,
            },
            rejection_reasons,
            source_sha256: source_sha256.clone(),
        };
        serde_json::to_writer(&mut output, &episode)?;
        output.write_all(b"\n")?;
        emitted += 1;
        cutoff = cutoff.saturating_add(stride_ms);
    }
    output.flush()?;
    output.get_ref().sync_all()?;
    let dataset_sha = sha256_file(&dataset_path)?;
    atomic_json::write_pretty_durable_new(
        &args.output_dir.join("manifest.json"),
        &json!({
            "schema_version":"absorption_episode_dataset_manifest.v1",
            "record_schema_version":ABSORPTION_EPISODE_SCHEMA_V1,
            "symbol":args.symbol,"start_ms":args.start_ms,"end_ms":args.end_ms,
            "stride_secs":args.stride_secs,"horizons_secs":HORIZONS_SECS,
            "episode_count":emitted,"rejected_episode_count":rejected,
            "dataset_sha256":dataset_sha,"agg_trade_sha256":agg_sha,
            "agg_trade_source":agg_source_name,
            "depth_manifest_set_sha256":depth_sha,"wall_manifest_set_sha256":wall_sha,
        "depth_coverage":depth.coverage,"wall_manifest_count":wall_manifests.len(),
        "missing_wall_data_partition_count":missing_wall_data_partitions,
            "evidence_tier":"EXACT_LOCAL","actionable":false,"release_ready":false
        }),
    )?;
    module.health(
        HealthState::Healthy,
        format!("built {emitted} absorption episodes"),
    );
    module.stopped();
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{parse_agg_trade_line, parse_wall_payload};
    use trading_research::absorption_episode::PriceSide;

    #[test]
    fn parses_agg_trade_evidence_without_reversing_aggressor_semantics() {
        let row = parse_agg_trade_line(
            "agg_trade_evidence.v1,10,20,21,BTCUSDT,100.5,2.0,1000,true,1010,1020",
        )
        .unwrap();
        assert!(row.is_buyer_maker);
        assert_eq!(row.exchange_event_time_ms, 1010);
        assert_eq!(row.price, 100.5);
    }

    #[test]
    fn parses_wall_lifecycle_observation_side_and_quantities() {
        let payload = r#"{
          "current_state":"active",
          "wall_id":"wall-1",
          "observation":{
            "wall_id":"wall-1","observed_at":"2026-09-20T01:07:12.931Z",
            "side":"Above","current_distance_bps":2.5,"current_notional_usdt":1000.0,
            "refilled_quantity":3.0,"matched_trade_quantity":2.0,
            "estimated_cancelled_quantity":1.0,"sources_fresh":true,
            "depth_sequence_continuous":true
          }
        }"#;
        let wall = parse_wall_payload(1_789_866_432_931, payload).unwrap();
        assert_eq!(wall.side, PriceSide::Ask);
        assert_eq!(wall.refilled_quantity, 3.0);
    }
}
