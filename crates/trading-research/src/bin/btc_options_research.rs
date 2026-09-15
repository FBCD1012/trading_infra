use std::{
    collections::BTreeSet,
    io::{IsTerminal, Write},
    path::PathBuf,
    time::{Duration, Instant},
};

use anyhow::{Context, ensure};
use chrono::Utc;
use clap::Parser;
use trading_infra::{
    binance_options_rest::{BinanceOptionsRestClient, options_rate_limit_from_error},
    binance_options_ws::{
        DEFAULT_BINANCE_OPTIONS_WS, OPTIONS_STREAM_IDLE_TIMEOUT, OptionStreamEvent,
        OptionStreamTermination, build_options_raw_url, subscribe_options_stream_once,
    },
    observability::{
        HealthState, ModuleDescriptor, ModuleKind, ObservabilityLayer, init_process_observability,
    },
    process_lock::RecoverablePidLock,
};
use trading_research::btc_options::{
    collector::BtcOptionsCollectorV1,
    display::{
        OptionsDashboardHealthV1, render_current_structure_dashboard, render_dashboard_frame,
    },
    large_trades::{LargeTradeClassifierV1, LargeTradePolicyV1, LargeTradeWindowAccumulatorV1},
    persistence::{BtcOptionsRecorder, BtcOptionsRecorderConfig},
};

const GIB: u64 = 1024 * 1024 * 1024;

#[derive(Debug, Parser)]
#[command(about = "Collect and describe public BTC options markets (research only)")]
struct Args {
    #[arg(
        long,
        default_value = "/Users/dongqing/trading_system/logs/btc_options_research_v3"
    )]
    output_dir: PathBuf,
    #[arg(long, default_value_t = 5)]
    interval_sec: u64,
    #[arg(long, default_value_t = 30)]
    market_refresh_sec: u64,
    #[arg(long, default_value_t = 15)]
    catalogue_refresh_min: u64,
    #[arg(long, default_value_t = 60)]
    open_interest_refresh_sec: u64,
    #[arg(long, default_value_t = 60)]
    portrait_interval_sec: u64,
    #[arg(long, default_value_t = 30)]
    block_trade_interval_sec: u64,
    #[arg(long, default_value_t = 100)]
    block_trade_limit: u16,
    #[arg(long, default_value_t = 50_000.0)]
    large_trade_min_notional_usdt: f64,
    #[arg(long, default_value_t = 0.99)]
    large_trade_quantile: f64,
    #[arg(long, default_value_t = 100)]
    large_trade_min_reference_samples: usize,
    #[arg(long, default_value_t = 24)]
    large_trade_lookback_hours: u64,
    #[arg(long, default_value_t = 500.0)]
    large_trade_moneyness_band_bps: f64,
    #[arg(long, default_value_t = 15)]
    minimum_free_gib: u64,
    #[arg(long)]
    proxy: Option<String>,
    #[arg(long)]
    once: bool,
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let args = Args::parse();
    let observability = init_process_observability("btc-options-research")?;
    let collector_module = observability.module(ModuleDescriptor::new(
        "btc-options-collector",
        ObservabilityLayer::Research,
        env!("CARGO_PKG_VERSION"),
        ModuleKind::ResearchTask,
    ));
    collector_module.health(HealthState::Healthy, "collector initialized");
    ensure!(args.interval_sec > 0, "interval-sec must be positive");
    ensure!(
        args.market_refresh_sec > 0,
        "market-refresh-sec must be positive"
    );
    ensure!(
        args.block_trade_interval_sec > 0,
        "block-trade-interval-sec must be positive"
    );
    ensure!(
        (1..=500).contains(&args.block_trade_limit),
        "block-trade-limit must be 1..=500"
    );
    ensure!(
        args.portrait_interval_sec > 0,
        "portrait-interval-sec must be positive"
    );
    std::fs::create_dir_all(&args.output_dir)?;
    let _lock = RecoverablePidLock::acquire(
        &args.output_dir.join("btc_options_research_runtime.v1.lock"),
        "BTC options research collector",
    )?;
    let proxy = args.proxy.or_else(|| std::env::var("HTTPS_PROXY").ok());
    let client = BinanceOptionsRestClient::new(proxy.as_deref())?;
    let mut collector =
        BtcOptionsCollectorV1::new((args.market_refresh_sec.max(30) * 3 * 1_000) as i64);
    let large_trade_policy = LargeTradePolicyV1 {
        absolute_floor_usdt: args.large_trade_min_notional_usdt,
        quantile: args.large_trade_quantile,
        minimum_reference_samples: args.large_trade_min_reference_samples,
        reference_lookback_ms: i64::try_from(args.large_trade_lookback_hours)?
            .saturating_mul(3_600_000),
        maximum_reference_samples_per_bucket: 10_000,
        moneyness_band_bps: args.large_trade_moneyness_band_bps,
        settlement_lateness_ms: 5_000,
    }
    .validate()?;
    let mut large_trade_classifier = LargeTradeClassifierV1::new(large_trade_policy)?;
    let mut large_trade_windows =
        LargeTradeWindowAccumulatorV1::new(large_trade_policy.settlement_lateness_ms)?;
    let mut recorder = BtcOptionsRecorder::open(BtcOptionsRecorderConfig {
        root: args.output_dir.clone(),
        venue: "binance".into(),
        run_id: "btc-options-public-large-trades-v1".into(),
        config_hash: format!(
            "rest-ws-trades-v1-i{}-market{}-oi{}-block{}-floor{:.0}-q{:.6}-n{}-lookback{}-band{:.0}",
            args.interval_sec,
            args.market_refresh_sec,
            args.open_interest_refresh_sec,
            args.block_trade_interval_sec,
            large_trade_policy.absolute_floor_usdt,
            large_trade_policy.quantile,
            large_trade_policy.minimum_reference_samples,
            large_trade_policy.reference_lookback_ms,
            large_trade_policy.moneyness_band_bps,
        ),
        minimum_free_bytes: args.minimum_free_gib.saturating_mul(GIB),
        available_bytes_override: None,
    })?;

    println!("[启动] BTC Options 行情研究 V1 · RESEARCH ONLY · NO TRADE");
    println!("[范围] BTC公开期权 · 合约/IV/Greeks/OI/逐笔成交/官方Block · 不启动其他管道");
    println!(
        "[大单规则] 官方Block直接计数 · 普通成交需权利金≥{:.0}USDT且达到同类滚动Q{:.1} · 历史至少{}笔",
        large_trade_policy.absolute_floor_usdt,
        large_trade_policy.quantile * 100.0,
        large_trade_policy.minimum_reference_samples,
    );
    let (trade_sender, mut trade_receiver) = tokio::sync::mpsc::channel(16_384);
    if !args.once {
        let stream_url = build_options_raw_url(
            &std::env::var("BINANCE_OPTIONS_WS")
                .unwrap_or_else(|_| DEFAULT_BINANCE_OPTIONS_WS.into()),
            "btcusdt@optionTrade",
        )?;
        let stream_proxy = proxy.clone();
        tokio::spawn(async move {
            let reconnect_delays = [1_u64, 2, 5, 10, 30];
            let mut reconnect_attempt = 0_usize;
            loop {
                let connected_at = Instant::now();
                match subscribe_options_stream_once(
                    &stream_url,
                    stream_proxy.as_deref(),
                    OPTIONS_STREAM_IDLE_TIMEOUT,
                    trade_sender.clone(),
                )
                .await
                {
                    Ok(OptionStreamTermination::ReceiverClosed) => break,
                    Ok(OptionStreamTermination::Closed) => {}
                    Err(error) => eprintln!("\r\x1b[2K[重连] BTC期权逐笔流异常 · {error:#}"),
                }
                if connected_at.elapsed() >= Duration::from_secs(60) {
                    reconnect_attempt = 0;
                }
                let delay = reconnect_delays[reconnect_attempt.min(reconnect_delays.len() - 1)];
                eprintln!("\r\x1b[2K[重连] BTC期权逐笔流将在{delay}秒后重连");
                tokio::time::sleep(Duration::from_secs(delay)).await;
                reconnect_attempt = reconnect_attempt.saturating_add(1);
            }
        });
    }
    let mut last_catalogue_ms = i64::MIN;
    let mut last_market_refresh_ms = i64::MIN;
    let mut last_oi_ms = i64::MIN;
    let mut last_portrait_ms = i64::MIN;
    let mut last_block_trade_ms = i64::MIN;
    let mut rest_cooldown_until_ms = i64::MIN;
    let interactive_terminal = std::io::stdout().is_terminal() && !args.once;
    let mut dashboard_drawn = false;
    let mut ignored_historical_blocks = 0usize;
    loop {
        let now_ms = Utc::now().timestamp_millis();
        if now_ms >= rest_cooldown_until_ms
            && now_ms.saturating_sub(last_catalogue_ms)
                >= args.catalogue_refresh_min as i64 * 60_000
        {
            match client.fetch_exchange_info().await {
                Ok(catalogue) => {
                    collector.replace_catalogue(catalogue)?;
                    recorder.replace_catalogue(
                        collector.catalogue_time_ms().unwrap_or(now_ms),
                        &collector.contracts(),
                    )?;
                    last_catalogue_ms = now_ms;
                }
                Err(error) => {
                    register_rest_failure("合约目录", &error, now_ms, &mut rest_cooldown_until_ms);
                    if collector.catalogue_time_ms().is_none() && args.once {
                        return Err(error).context("BTC option catalogue unavailable");
                    }
                }
            }
        }
        if collector.catalogue_time_ms().is_none() {
            let wait_seconds = rest_cooldown_until_ms
                .saturating_sub(now_ms)
                .saturating_add(999)
                / 1_000;
            print!(
                "\r\x1b[2K[等待] BTC期权REST冷却/目录恢复 · 剩余={}s",
                wait_seconds.max(args.interval_sec as i64)
            );
            std::io::stdout().flush()?;
            tokio::time::sleep(Duration::from_secs(args.interval_sec)).await;
            continue;
        }

        let mut quotes_updated = false;
        if now_ms >= rest_cooldown_until_ms
            && now_ms.saturating_sub(last_market_refresh_ms)
                >= args.market_refresh_sec as i64 * 1_000
        {
            last_market_refresh_ms = now_ms;
            match client.fetch_marks().await {
                Ok(marks) => {
                    collector.merge_marks(marks)?;
                    quotes_updated = true;
                }
                Err(error) => register_rest_failure(
                    "Mark/Greeks",
                    &error,
                    now_ms,
                    &mut rest_cooldown_until_ms,
                ),
            }
            if now_ms >= rest_cooldown_until_ms {
                match client.fetch_tickers().await {
                    Ok(tickers) => {
                        collector.merge_tickers(tickers)?;
                        quotes_updated = true;
                    }
                    Err(error) => register_rest_failure(
                        "24h Ticker",
                        &error,
                        now_ms,
                        &mut rest_cooldown_until_ms,
                    ),
                }
            }
        }

        if now_ms >= rest_cooldown_until_ms
            && now_ms.saturating_sub(last_oi_ms) >= args.open_interest_refresh_sec as i64 * 1_000
        {
            for expiry in expiry_codes(&collector.contracts()) {
                match client.fetch_open_interest(&expiry).await {
                    Ok(rows) => collector.merge_open_interest(rows)?,
                    Err(error) => {
                        register_rest_failure(
                            &format!("到期日{expiry} OI"),
                            &error,
                            now_ms,
                            &mut rest_cooldown_until_ms,
                        );
                        if now_ms < rest_cooldown_until_ms {
                            break;
                        }
                    }
                }
            }
            last_oi_ms = now_ms;
        }

        let mut classified_trades = Vec::new();
        if now_ms >= rest_cooldown_until_ms
            && now_ms.saturating_sub(last_block_trade_ms)
                >= args.block_trade_interval_sec as i64 * 1_000
        {
            match client.fetch_block_trades(args.block_trade_limit).await {
                Ok(mut rows) => {
                    rows.sort_by_key(|row| (row.trade_time_ms, row.trade_id));
                    let batch = collector.normalize_block_trade_batch(rows);
                    ignored_historical_blocks = batch.ignored_unknown_contracts;
                    for input in batch.trades {
                        match large_trade_classifier.classify(input) {
                            Ok(Some(trade)) => {
                                if recorder.is_trade_new(&trade) {
                                    large_trade_windows.observe(&trade)?;
                                    classified_trades.push(trade);
                                }
                            }
                            Ok(None) => {}
                            Err(_) => ignored_historical_blocks += 1,
                        }
                    }
                }
                Err(error) => {
                    register_rest_failure("官方Block", &error, now_ms, &mut rest_cooldown_until_ms)
                }
            }
            last_block_trade_ms = now_ms;
        }
        while let Ok(event) = trade_receiver.try_recv() {
            let OptionStreamEvent::Trade(row) = event else {
                continue;
            };
            let received_time_ms = Utc::now().timestamp_millis();
            match collector
                .normalize_public_trade(row, received_time_ms)
                .and_then(|input| large_trade_classifier.classify(input))
            {
                Ok(Some(trade)) => {
                    if recorder.is_trade_new(&trade) {
                        large_trade_windows.observe(&trade)?;
                        classified_trades.push(trade);
                    }
                }
                Ok(None) => {}
                Err(error) => eprintln!("\n[忽略] BTC期权逐笔无法归一化 · {error:#}"),
            }
        }
        let trades_written = recorder.append_trades(&classified_trades)?;
        let mut windows_written = true;
        let finalized_windows = large_trade_windows.finalize_ready(now_ms)?;
        for window in &finalized_windows {
            windows_written &= recorder.append_large_trade_window(&window)?;
        }

        let raw_written = if quotes_updated {
            recorder.append_quotes(&collector.quotes())?
        } else {
            true
        };
        let portrait = collector.portrait(Utc::now().timestamp_millis())?;
        let portrait_due =
            now_ms.saturating_sub(last_portrait_ms) >= args.portrait_interval_sec as i64 * 1_000;
        let portrait_written = if portrait_due {
            let written = recorder.append_portrait(&portrait)?;
            // Display cadence must not depend on persistence. When the disk guard pauses
            // writes, retaining the old timestamp would print the full portrait every loop.
            last_portrait_ms = now_ms;
            written
        } else {
            true
        };
        let persistence = if raw_written && portrait_written && trades_written && windows_written {
            "正常"
        } else {
            "暂停(低磁盘)"
        };
        if interactive_terminal || portrait_due || args.once {
            let dashboard = render_current_structure_dashboard(
                &portrait,
                OptionsDashboardHealthV1 {
                    rest: if now_ms < rest_cooldown_until_ms {
                        "冷却"
                    } else {
                        "正常"
                    },
                    websocket: if args.once { "关闭" } else { "监听中" },
                    persistence,
                    ignored_historical_blocks,
                },
            );
            print!(
                "{}",
                render_dashboard_frame(&dashboard, interactive_terminal, dashboard_drawn)
            );
            std::io::stdout().flush()?;
            dashboard_drawn = interactive_terminal;
        }
        if args.once {
            break;
        }
        tokio::time::sleep(Duration::from_secs(args.interval_sec)).await;
    }
    Ok(())
}

fn register_rest_failure(
    source: &str,
    error: &anyhow::Error,
    now_ms: i64,
    cooldown_until_ms: &mut i64,
) {
    if let Some(cooldown) = options_rate_limit_from_error(error) {
        let cooldown_ms = i64::try_from(cooldown.as_millis()).unwrap_or(i64::MAX);
        *cooldown_until_ms = (*cooldown_until_ms).max(now_ms.saturating_add(cooldown_ms));
        eprintln!(
            "\r\x1b[2K[限流保护] {source} · REST暂停{}秒，逐笔WebSocket继续采集 · {error:#}",
            cooldown.as_secs()
        );
    } else {
        eprintln!("\r\x1b[2K[降级] {source}暂不可用，保留上一份行情 · {error:#}");
    }
}

fn expiry_codes(
    contracts: &[trading_research::btc_options::BtcOptionContractV1],
) -> BTreeSet<String> {
    contracts
        .iter()
        .filter_map(|contract| {
            let value = contract.symbol.split('-').nth(1)?;
            (value.len() == 6 && value.bytes().all(|byte| byte.is_ascii_digit()))
                .then(|| value.to_string())
        })
        .collect()
}
