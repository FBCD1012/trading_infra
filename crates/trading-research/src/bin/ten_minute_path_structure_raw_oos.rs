use std::{
    collections::BTreeMap,
    io::{self, Write},
    path::PathBuf,
    thread,
    time::Duration,
};

use anyhow::{Context, ensure};
use chrono::{TimeZone, Utc};
use clap::Parser;
use trading_core::{
    liquidity_service::AggTradeSnapshot,
    path_structure_raw_v2::{
        PATH_STRUCTURE_RAW_SCHEMA_V2, PathStructureRawLabelPolicyV2, PathStructureRawObservationV2,
        PathStructureRawTrajectoryPointV2,
    },
};
use trading_infra::{
    path_structure_sources::PathStructureLiquidityClient, process_lock::RecoverablePidLock,
};
use trading_research::ten_minute_path_structure_raw_v2::{
    PathStructureRawRecorderConfigV2, PathStructureRawRecorderV2,
};

const WINDOW_MS: i64 = 600_000;
const FREEZE_GRACE_MS: i64 = 1_000;
const CONFIG_HASH: &str = "path-structure-raw-live-v2-default";

#[derive(Debug, Parser)]
#[command(about = "Collect raw T0-to-T0+600 path facts (research only)")]
struct Args {
    #[arg(long, default_value = "http://127.0.0.1:8787/v1/liquidity/snapshot")]
    liquidity_url: String,
    #[arg(long)]
    output_dir: PathBuf,
    #[arg(long, default_value_t = 250)]
    interval_ms: u64,
    #[arg(long, default_value_t = 3_000)]
    maximum_source_age_ms: i64,
    #[arg(long)]
    once: bool,
}

fn main() -> anyhow::Result<()> {
    let args = Args::parse();
    ensure!(args.interval_ms > 0, "interval-ms must be positive");
    ensure!(
        args.maximum_source_age_ms >= 0,
        "maximum-source-age-ms must be non-negative"
    );
    std::fs::create_dir_all(&args.output_dir)?;
    let _lock = RecoverablePidLock::acquire(
        &args.output_dir.join("path_structure_raw_runtime_v2.lock"),
        "ten-minute raw path structure Future OOS",
    )?;
    let now_ms = Utc::now().timestamp_millis();
    let mut recorder = PathStructureRawRecorderV2::open(PathStructureRawRecorderConfigV2 {
        output_dir: args.output_dir,
        created_at_ms: now_ms,
        config_hash: CONFIG_HASH.into(),
        label_policy: PathStructureRawLabelPolicyV2::default(),
    })?;
    let client = PathStructureLiquidityClient::new(
        args.liquidity_url,
        Duration::from_millis(args.interval_ms.max(1_000)),
    )?;
    let mut trades = BTreeMap::<u64, AggTradeSnapshot>::new();
    let first_complete_window = ((now_ms + WINDOW_MS - 1) / WINDOW_MS) * WINDOW_MS;
    let mut last_status_second = i64::MIN;
    let mut last_error = String::new();
    println!("[启动] Path Structure RAW V2 · 真实T0→T0+600 · RESEARCH ONLY · NO TRADE");
    loop {
        let now_ms = Utc::now().timestamp_millis();
        let facts = match client.fetch_fresh(now_ms, args.maximum_source_age_ms) {
            Ok(facts) => {
                last_error.clear();
                facts
            }
            Err(error) => {
                let message = format!("Liquidity不可用 · {error:#}");
                if message != last_error {
                    println!("\r\x1b[2K[等待] {message}");
                    last_error = message;
                }
                if args.once {
                    return Err(error);
                }
                thread::sleep(Duration::from_millis(args.interval_ms));
                continue;
            }
        };
        for trade in &facts.recent_agg_trades {
            if let Some(id) = trade.aggregate_trade_id {
                trades.insert(id, trade.clone());
            }
        }
        let cutoff = now_ms - WINDOW_MS - 10_000;
        trades.retain(|_, trade| trade.ts.timestamp_millis() >= cutoff);

        freeze_t0(
            &mut recorder,
            trades.values(),
            &facts.symbol,
            first_complete_window,
            now_ms,
        )?;
        record_due_seconds(
            &mut recorder,
            trades.values(),
            now_ms,
            args.maximum_source_age_ms,
        )?;
        let settled = recorder.settle_due(now_ms)?;
        if settled > 0 {
            let settlement = recorder.state().settlements.last().expect("new settlement");
            println!(
                "\r\x1b[2K[路径结算] 类别={:?} · 上行={:?} · 最大上冲={:.2?}bps · 最大下探={:.2?}bps · 可训练={}",
                settlement.path_class,
                settlement.settled_up,
                settlement.max_upper_excursion_bps,
                settlement.max_lower_excursion_bps,
                settlement.trainable,
            );
        }
        if args.once {
            break;
        }
        let second = now_ms / 1_000;
        if second != last_status_second {
            print!(
                "\r\x1b[2K{}",
                live_status(&recorder, first_complete_window, now_ms)
            );
            io::stdout().flush()?;
            last_status_second = second;
        }
        thread::sleep(Duration::from_millis(args.interval_ms));
    }
    Ok(())
}

fn freeze_t0<'a>(
    recorder: &mut PathStructureRawRecorderV2,
    trades: impl Iterator<Item = &'a AggTradeSnapshot>,
    symbol: &str,
    first_complete_window: i64,
    now_ms: i64,
) -> anyhow::Result<()> {
    let window_start_ms = (now_ms / WINDOW_MS) * WINDOW_MS;
    if window_start_ms < first_complete_window
        || !(window_start_ms..=window_start_ms + FREEZE_GRACE_MS).contains(&now_ms)
    {
        return Ok(());
    }
    let strike = trades
        .filter(|trade| trade.ts.timestamp_millis() <= window_start_ms)
        .max_by_key(|trade| trade.ts.timestamp_millis());
    let Some(strike) = strike else { return Ok(()) };
    let source_as_of_ms = strike.ts.timestamp_millis();
    recorder.record_observation(
        PathStructureRawObservationV2 {
            schema_version: PATH_STRUCTURE_RAW_SCHEMA_V2.into(),
            event_id: format!("path-raw-v2:{symbol}:{window_start_ms}"),
            symbol: symbol.into(),
            window_start_ms,
            target_settlement_ms: window_start_ms + WINDOW_MS,
            observation_time_ms: window_start_ms,
            strike_price: strike.price,
            source_as_of_ms,
            source_age_ms: window_start_ms - source_as_of_ms,
            source_sequence_continuous: true,
            config_hash: CONFIG_HASH.into(),
            actionable: false,
        },
        now_ms,
    )?;
    Ok(())
}

fn record_due_seconds<'a>(
    recorder: &mut PathStructureRawRecorderV2,
    trades: impl Iterator<Item = &'a AggTradeSnapshot> + Clone,
    now_ms: i64,
    maximum_source_age_ms: i64,
) -> anyhow::Result<()> {
    let observations = recorder.active_observations().cloned().collect::<Vec<_>>();
    for observation in observations {
        let second_ms = (now_ms / 1_000) * 1_000;
        if second_ms < observation.window_start_ms || second_ms > observation.target_settlement_ms {
            continue;
        }
        let latest = trades
            .clone()
            .filter(|trade| trade.ts.timestamp_millis() <= second_ms)
            .max_by_key(|trade| trade.ts.timestamp_millis())
            .context("raw path has no trade at sampled second")?;
        let interval_start = second_ms - 1_000;
        let selected = trades
            .clone()
            .filter(|trade| {
                let ts = trade.ts.timestamp_millis();
                ts > interval_start && ts <= second_ms
            })
            .collect::<Vec<_>>();
        let (buy, sell, maximum) =
            selected
                .iter()
                .fold((0.0_f64, 0.0_f64, 0.0_f64), |acc, trade| {
                    let notional = trade.price * trade.quantity;
                    if trade.aggressive_buy {
                        (acc.0 + notional, acc.1, acc.2.max(notional))
                    } else {
                        (acc.0, acc.1 + notional, acc.2.max(notional))
                    }
                });
        let as_of_ms = latest.ts.timestamp_millis();
        recorder.record_trajectory(PathStructureRawTrajectoryPointV2 {
            schema_version: PATH_STRUCTURE_RAW_SCHEMA_V2.into(),
            event_id: observation.event_id.clone(),
            window_start_ms: observation.window_start_ms,
            target_settlement_ms: observation.target_settlement_ms,
            second_ms,
            as_of_ms,
            reference_price: latest.price,
            signed_distance_to_strike_bps: (latest.price / observation.strike_price - 1.0)
                * 10_000.0,
            aggressive_buy_notional: buy,
            aggressive_sell_notional: sell,
            trade_count: selected.len(),
            max_trade_notional: maximum,
            source_age_ms: second_ms - as_of_ms,
            sequence_continuous: true,
            valid: second_ms - as_of_ms <= maximum_source_age_ms,
            actionable: false,
        })?;
    }
    Ok(())
}

fn live_status(
    recorder: &PathStructureRawRecorderV2,
    first_complete_window: i64,
    now_ms: i64,
) -> String {
    if let Some(active) = recorder.active_observations().next() {
        return format!(
            "[实时路径] {}→{} · 真实轨迹采集中 · 结算倒计时={} · 冻结={} · 结算={}",
            clock(active.window_start_ms),
            clock(active.target_settlement_ms),
            countdown(active.target_settlement_ms - now_ms),
            recorder.state().observations.len(),
            recorder.state().settlements.len(),
        );
    }
    let next = first_complete_window.max(((now_ms + WINDOW_MS - 1) / WINDOW_MS) * WINDOW_MS);
    format!(
        "[等待T0] 下一完整窗口={}→{} · 倒计时={} · 冻结={} · 结算={}",
        clock(next),
        clock(next + WINDOW_MS),
        countdown(next - now_ms),
        recorder.state().observations.len(),
        recorder.state().settlements.len(),
    )
}

fn clock(ms: i64) -> String {
    Utc.timestamp_millis_opt(ms)
        .single()
        .expect("valid timestamp")
        .with_timezone(&chrono::Local)
        .format("%H:%M:%S")
        .to_string()
}

fn countdown(remaining_ms: i64) -> String {
    let seconds = remaining_ms.max(0) / 1_000;
    format!("{:02}:{:02}", seconds / 60, seconds % 60)
}
