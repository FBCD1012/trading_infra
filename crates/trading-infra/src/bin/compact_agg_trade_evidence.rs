use anyhow::{Context, Result, ensure};
use clap::Parser;
use std::{
    fs::File,
    io::{BufRead, BufReader},
    path::PathBuf,
};
use trading_infra::{
    agg_trade_compact::{
        AGG_TRADE_EVIDENCE_HEADER_V1, AggTradeCompactSecondV1, AggTradeSecondAccumulator,
        parse_agg_trade_evidence_csv_line, write_hour_partition,
    },
    observability::{
        HealthState, ModuleDescriptor, ModuleKind, ObservabilityLayer, init_process_observability,
    },
};

#[derive(Parser)]
#[command(about = "Compact persisted aggTrade evidence into verified immutable hours")]
struct Args {
    #[arg(long, default_value = "logs/agg_trade_evidence_v1.csv")]
    input: PathBuf,
    #[arg(
        long,
        default_value = "artifacts/research_streams/agg_trade_compact_v1"
    )]
    output_root: PathBuf,
    #[arg(long, default_value = "BTCUSDT")]
    symbol: String,
    #[arg(long)]
    start_ms: i64,
    #[arg(long)]
    end_ms: i64,
}

fn publish_hour(
    output_root: &std::path::Path,
    symbol: &str,
    hour_start_ms: i64,
    rows: &mut Vec<AggTradeCompactSecondV1>,
) -> Result<u64> {
    if rows.is_empty() {
        return Ok(0);
    }
    let count = rows.len() as u64;
    write_hour_partition(output_root, symbol, hour_start_ms, rows)?;
    rows.clear();
    Ok(count)
}

fn main() -> Result<()> {
    let args = Args::parse();
    let hour_ms = 3_600_000_i64;
    ensure!(args.start_ms < args.end_ms, "invalid compaction range");
    ensure!(
        args.start_ms.rem_euclid(hour_ms) == 0,
        "start_ms must be hour aligned"
    );
    ensure!(
        args.end_ms.rem_euclid(hour_ms) == 0,
        "end_ms must be hour aligned"
    );
    let obs = init_process_observability("compact-agg-trade-evidence")?;
    let module = obs.module(ModuleDescriptor::new(
        "compact-agg-trade-evidence",
        ObservabilityLayer::Infrastructure,
        "agg_trade_compact_second.v1",
        ModuleKind::ResearchTask,
    ));
    module.started();
    let mut reader = BufReader::new(File::open(&args.input)?);
    let mut line = String::new();
    ensure!(
        reader.read_line(&mut line)? > 0,
        "aggTrade evidence is empty"
    );
    ensure!(
        line.trim_end() == AGG_TRADE_EVIDENCE_HEADER_V1,
        "aggTrade evidence header mismatch"
    );
    let mut current_bucket = None::<i64>;
    let mut accumulator = None::<AggTradeSecondAccumulator>;
    let mut current_hour = None::<i64>;
    let mut hour_rows = Vec::new();
    let mut published_hours = 0_u64;
    let mut published_seconds = 0_u64;
    loop {
        line.clear();
        if reader.read_line(&mut line)? == 0 {
            break;
        }
        let row = parse_agg_trade_evidence_csv_line(line.trim_end())?;
        if row.exchange_event_time_ms < args.start_ms {
            continue;
        }
        if row.exchange_event_time_ms >= args.end_ms {
            break;
        }
        if row.symbol != args.symbol {
            continue;
        }
        let bucket = row.exchange_event_time_ms.div_euclid(1_000) * 1_000;
        let hour = bucket.div_euclid(hour_ms) * hour_ms;
        if current_bucket.is_some_and(|value| value != bucket) {
            hour_rows.push(
                accumulator
                    .take()
                    .context("missing second accumulator")?
                    .finish()?,
            );
        }
        if current_hour.is_some_and(|value| value != hour) {
            published_seconds += publish_hour(
                &args.output_root,
                &args.symbol,
                current_hour.unwrap(),
                &mut hour_rows,
            )?;
            published_hours += 1;
        }
        if current_bucket != Some(bucket) {
            accumulator = Some(AggTradeSecondAccumulator::new(&args.symbol, bucket)?);
            current_bucket = Some(bucket);
        }
        current_hour = Some(hour);
        accumulator
            .as_mut()
            .expect("second accumulator")
            .observe(&row)?;
    }
    if let Some(accumulator) = accumulator.take() {
        hour_rows.push(accumulator.finish()?);
    }
    if let Some(hour) = current_hour {
        published_seconds += publish_hour(&args.output_root, &args.symbol, hour, &mut hour_rows)?;
        published_hours += 1;
    }
    module.health(
        HealthState::Healthy,
        format!("published {published_hours} hours and {published_seconds} seconds"),
    );
    module.stopped();
    Ok(())
}
