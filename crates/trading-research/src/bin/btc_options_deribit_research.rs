use std::{
    io::{IsTerminal, Write},
    path::PathBuf,
    sync::Arc,
    time::{Duration, Instant},
};

use anyhow::ensure;
use chrono::Utc;
use clap::Parser;
use tokio::sync::{RwLock, mpsc};
use trading_infra::{
    deribit_options_rest::DeribitOptionsRestClient,
    deribit_options_ws::{
        DEFAULT_DERIBIT_WS, DERIBIT_STREAM_IDLE_TIMEOUT, DeribitOptionStreamEvent,
        subscribe_deribit_once,
    },
    observability::{
        HealthState, ModuleDescriptor, ModuleKind, ObservabilityLayer, init_process_observability,
    },
    process_lock::RecoverablePidLock,
};
use trading_research::btc_options::{
    collector::BtcOptionsCollectorV1,
    deribit_runtime::{DeribitTradeCursorV1, build_subscription_plan},
    display::{
        OptionsDashboardHealthV1, render_dashboard_frame, render_deribit_near_spot_dashboard,
    },
    large_trades::{LargeTradeClassifierV1, LargeTradePolicyV1, LargeTradeWindowAccumulatorV1},
    persistence::{BtcOptionsRecorder, BtcOptionsRecorderConfig},
    telegram::{
        NotificationOriginV1, TenMinuteTelegramSchedulerV1, build_large_trade_intent,
        build_startup_intent,
    },
    telegram_dispatch::TelegramDispatcherV1,
};

const GIB: u64 = 1024 * 1024 * 1024;
const DAY_MS: i64 = 86_400_000;

#[derive(Debug, Parser)]
#[command(about = "Collect public Deribit BTC options structure (research only)")]
struct Args {
    #[arg(
        long,
        default_value = "/Users/dongqing/trading_system/logs/btc_options_deribit_v1"
    )]
    output_dir: PathBuf,
    #[arg(long, default_value_t = 5)]
    interval_sec: u64,
    #[arg(long, default_value_t = 30)]
    market_refresh_sec: u64,
    #[arg(long, default_value_t = 30)]
    snapshot_interval_sec: u64,
    #[arg(long, default_value_t = 15)]
    catalogue_refresh_min: u64,
    #[arg(long, default_value_t = 12)]
    maximum_book_contracts: usize,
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
    let observability = init_process_observability("btc-options-deribit-research")?;
    let collector_module = observability.module(ModuleDescriptor::new(
        "btc-options-deribit-collector",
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
        args.snapshot_interval_sec > 0,
        "snapshot-interval-sec must be positive"
    );
    ensure!(
        args.catalogue_refresh_min > 0,
        "catalogue-refresh-min must be positive"
    );
    std::fs::create_dir_all(&args.output_dir)?;
    let _lock = RecoverablePidLock::acquire(
        &args.output_dir.join("btc_options_deribit_runtime.v1.lock"),
        "Deribit BTC options research collector",
    )?;
    let proxy = args.proxy.or_else(|| std::env::var("HTTPS_PROXY").ok());
    let client = DeribitOptionsRestClient::new(proxy.as_deref())?;
    let mut collector = BtcOptionsCollectorV1::new(
        i64::try_from(args.market_refresh_sec.max(30))?.saturating_mul(3_000),
    );
    let policy = LargeTradePolicyV1 {
        absolute_floor_usdt: 50_000.0,
        quantile: 0.99,
        minimum_reference_samples: 100,
        reference_lookback_ms: DAY_MS,
        maximum_reference_samples_per_bucket: 10_000,
        moneyness_band_bps: 500.0,
        settlement_lateness_ms: 5_000,
    }
    .validate()?;
    let mut classifier = LargeTradeClassifierV1::new(policy)?;
    let mut windows = LargeTradeWindowAccumulatorV1::new(policy.settlement_lateness_ms)?;
    let mut recorder = BtcOptionsRecorder::open(BtcOptionsRecorderConfig {
        root: args.output_dir.clone(),
        venue: "deribit".into(),
        run_id: "deribit-btc-options-public-v1".into(),
        config_hash: format!(
            "deribit-24h-v1-i{}-rest{}-snapshot{}-books{}",
            args.interval_sec,
            args.market_refresh_sec,
            args.snapshot_interval_sec,
            args.maximum_book_contracts
        ),
        minimum_free_bytes: args.minimum_free_gib.saturating_mul(GIB),
        available_bytes_override: None,
    })?;
    let telegram = TelegramDispatcherV1::from_environment(args.output_dir.clone())?;

    println!("[启动] BTC期权结构 · 来源=Deribit · RESEARCH ONLY · NO TRADE");
    println!("[范围] 仅未来24小时BTC期权 · 实时成交/Ticker/指数/精选盘口 · 不启动其他管道");
    println!(
        "[推送] Telegram={} · 大单即时 · 结构每10分钟",
        if telegram.is_some() {
            "已启用"
        } else {
            "未配置"
        }
    );

    let now_ms = Utc::now().timestamp_millis();
    if let Some(dispatcher) = telegram.as_ref() {
        let _ = dispatcher.submit(build_startup_intent(now_ms));
    }

    let (now_ms, instruments) = fetch_initial_catalogue(&client).await;
    collector.replace_deribit_catalogue(now_ms, instruments)?;
    let summary_receive_ms = Utc::now().timestamp_millis();
    let summaries = client.fetch_book_summaries(summary_receive_ms).await?;
    collector.merge_deribit_summaries(summaries)?;
    recorder.replace_catalogue(now_ms, &collector.contracts())?;

    let plan = build_subscription_plan(
        &collector.contracts(),
        &collector.quotes(),
        args.maximum_book_contracts,
    )?;
    println!(
        "[订阅] Ticker={} · 精选盘口={} · 全市场逐笔=开启",
        plan.ticker_contracts, plan.book_contracts
    );
    let channels = Arc::new(RwLock::new(plan.channels));
    let (sender, mut receiver) = mpsc::channel(32_768);
    if !args.once {
        spawn_websocket_loop(channels.clone(), sender, proxy.clone());
    }

    let interactive = std::io::stdout().is_terminal() && !args.once;
    let mut dashboard_drawn = false;
    let mut last_catalogue_ms = now_ms;
    let mut last_rest_exchange_ms = collector
        .quotes()
        .iter()
        .map(|quote| quote.event_time_ms)
        .max();
    let mut last_rest_receive_ms = Some(summary_receive_ms);
    let mut last_stream_exchange_ms = None;
    let mut last_stream_receive_ms = None;
    let mut last_history_poll_ms = i64::MIN;
    let mut last_snapshot_ms = i64::MIN;
    let mut cursor = DeribitTradeCursorV1::default();
    let mut ignored_unknown = 0usize;
    let mut telegram_summaries = TenMinuteTelegramSchedulerV1::default();

    loop {
        let now_ms = Utc::now().timestamp_millis();
        if now_ms.saturating_sub(last_catalogue_ms)
            >= i64::try_from(args.catalogue_refresh_min)?.saturating_mul(60_000)
        {
            match client.fetch_instruments(now_ms, DAY_MS).await {
                Ok(instruments) => {
                    collector.replace_deribit_catalogue(now_ms, instruments)?;
                    recorder.replace_catalogue(now_ms, &collector.contracts())?;
                    let next = build_subscription_plan(
                        &collector.contracts(),
                        &collector.quotes(),
                        args.maximum_book_contracts,
                    )?;
                    *channels.write().await = next.channels;
                    last_catalogue_ms = now_ms;
                }
                Err(error) => eprintln!("\r\x1b[2K[降级] Deribit合约目录暂不可用 · {error:#}"),
            }
        }

        if last_rest_receive_ms.is_none_or(|last| {
            now_ms.saturating_sub(last)
                >= i64::try_from(args.market_refresh_sec).unwrap_or(30) * 1_000
        }) {
            match client.fetch_book_summaries(now_ms).await {
                Ok(rows) => {
                    last_rest_exchange_ms = rows.iter().map(|row| row.exchange_time_ms).max();
                    last_rest_receive_ms = Some(now_ms);
                    collector.merge_deribit_summaries(rows)?;
                }
                Err(error) => eprintln!("\r\x1b[2K[降级] Deribit REST心跳暂不可用 · {error:#}"),
            }
        }

        let mut trade_rows = Vec::new();
        while let Ok(event) = receiver.try_recv() {
            match event {
                DeribitOptionStreamEvent::Trades(rows) => {
                    if let Some(row) = rows.last() {
                        last_stream_exchange_ms = Some(row.timestamp_ms);
                        last_stream_receive_ms = Some(row.received_time_ms);
                    }
                    trade_rows.extend(
                        cursor
                            .accept_batch(rows)
                            .into_iter()
                            .map(|row| (row, NotificationOriginV1::LiveStream)),
                    );
                }
                DeribitOptionStreamEvent::Ticker(row) => {
                    last_stream_exchange_ms = Some(row.exchange_time_ms);
                    last_stream_receive_ms = Some(row.received_time_ms);
                    collector.merge_deribit_ticker(row)?;
                }
                DeribitOptionStreamEvent::Index(row) => {
                    last_stream_exchange_ms = Some(row.exchange_time_ms);
                    last_stream_receive_ms = Some(row.received_time_ms);
                }
                DeribitOptionStreamEvent::Book(row) => {
                    last_stream_exchange_ms = Some(row.exchange_time_ms);
                    last_stream_receive_ms = Some(row.received_time_ms);
                }
            }
        }

        if !args.once && now_ms.saturating_sub(last_history_poll_ms) >= 30_000 {
            let start_ms = cursor
                .backfill_start_ms()
                .unwrap_or_else(|| now_ms.saturating_sub(60_000));
            let end_ms = now_ms.saturating_sub(5_000);
            if end_ms >= start_ms {
                match client
                    .fetch_trade_history(start_ms, end_ms, 1_000, now_ms)
                    .await
                {
                    Ok(page) => trade_rows.extend(
                        cursor
                            .accept_batch(page.trades)
                            .into_iter()
                            .map(|row| (row, NotificationOriginV1::Recovery)),
                    ),
                    Err(error) => {
                        eprintln!("\r\x1b[2K[降级] Deribit成交缺口回补暂不可用 · {error:#}")
                    }
                }
            }
            last_history_poll_ms = now_ms;
        }

        let mut classified = Vec::new();
        for (row, origin) in trade_rows {
            match collector
                .normalize_deribit_trade(row)
                .and_then(|input| classifier.classify(input))
            {
                Ok(Some(trade)) if recorder.is_trade_new(&trade) => {
                    windows.observe(&trade)?;
                    if let Some(intent) = build_large_trade_intent("deribit", &trade, origin)
                        && let Some(dispatcher) = telegram.as_ref()
                    {
                        let _ = dispatcher.submit(intent);
                    }
                    classified.push(trade);
                }
                Ok(_) => {}
                Err(_) => ignored_unknown = ignored_unknown.saturating_add(1),
            }
        }
        let trades_written = recorder.append_trades(&classified)?;
        let snapshot_due = now_ms.saturating_sub(last_snapshot_ms)
            >= i64::try_from(args.snapshot_interval_sec)?.saturating_mul(1_000);
        let quotes_written = if snapshot_due {
            recorder.append_quotes(&collector.quotes())?
        } else {
            true
        };
        let portrait = collector.portrait(now_ms)?;
        let near_spot_chains = collector.near_spot_chains(now_ms, 2, 5)?;
        if let Some(dispatcher) = telegram.as_ref() {
            let completed = windows.snapshot_for_time(now_ms.saturating_sub(600_000))?;
            if let Some(intent) =
                telegram_summaries.build_summary(&portrait, &near_spot_chains, &completed)
            {
                let _ = dispatcher.submit(intent);
            }
        }
        let mut windows_written = true;
        for window in windows.finalize_ready(now_ms)? {
            windows_written &= recorder.append_large_trade_window(&window)?;
        }
        let portrait_written = if snapshot_due {
            let written = recorder.append_portrait(&portrait)?;
            last_snapshot_ms = now_ms;
            written
        } else {
            true
        };
        let persistence = if trades_written && quotes_written && windows_written && portrait_written
        {
            "正常"
        } else {
            "暂停(低磁盘)"
        };
        let rest_health = age_label("REST年龄", last_rest_exchange_ms, now_ms);
        let ws_health = if args.once {
            "关闭".into()
        } else {
            age_label(
                "WS年龄",
                last_stream_receive_ms.or(last_stream_exchange_ms),
                now_ms,
            )
        };
        let dashboard = render_deribit_near_spot_dashboard(
            &portrait,
            &near_spot_chains,
            OptionsDashboardHealthV1 {
                rest: &rest_health,
                websocket: &ws_health,
                persistence,
                ignored_historical_blocks: ignored_unknown,
            },
        );
        print!(
            "{}",
            render_dashboard_frame(&dashboard, interactive, dashboard_drawn)
        );
        std::io::stdout().flush()?;
        dashboard_drawn = interactive;
        if args.once {
            break;
        }
        tokio::time::sleep(Duration::from_secs(args.interval_sec)).await;
    }
    Ok(())
}

async fn fetch_initial_catalogue(
    client: &DeribitOptionsRestClient,
) -> (
    i64,
    Vec<trading_infra::deribit_options_rest::DeribitOptionInstrumentWire>,
) {
    let mut attempts = 0_u64;
    loop {
        let now_ms = Utc::now().timestamp_millis();
        match client.fetch_instruments(now_ms, DAY_MS).await {
            Ok(instruments) => return (now_ms, instruments),
            Err(error) => {
                attempts = attempts.saturating_add(1);
                eprintln!(
                    "[等待] Deribit合约目录请求超时或不可用 · 第{attempts}次失败 · 5秒后重试 · {error:#}"
                );
                tokio::time::sleep(Duration::from_secs(5)).await;
            }
        }
    }
}

fn spawn_websocket_loop(
    channels: Arc<RwLock<Vec<String>>>,
    sender: mpsc::Sender<DeribitOptionStreamEvent>,
    proxy: Option<String>,
) {
    tokio::spawn(async move {
        let delays = [1_u64, 2, 5, 10, 30];
        let mut attempt = 0usize;
        loop {
            let generation = channels.read().await.clone();
            let connected_at = Instant::now();
            let url = std::env::var("DERIBIT_WS").unwrap_or_else(|_| DEFAULT_DERIBIT_WS.into());
            let result = tokio::time::timeout(
                Duration::from_secs(15 * 60),
                subscribe_deribit_once(
                    &url,
                    proxy.as_deref(),
                    &generation,
                    DERIBIT_STREAM_IDLE_TIMEOUT,
                    sender.clone(),
                ),
            )
            .await;
            if sender.is_closed() {
                break;
            }
            if let Ok(Err(error)) = result {
                eprintln!("\r\x1b[2K[重连] Deribit期权流异常 · {error:#}");
            }
            if connected_at.elapsed() >= Duration::from_secs(60) {
                attempt = 0;
            }
            let delay = delays[attempt.min(delays.len() - 1)];
            eprintln!("\r\x1b[2K[重连] Deribit期权流将在{delay}秒后重连并回补成交");
            tokio::time::sleep(Duration::from_secs(delay)).await;
            attempt = attempt.saturating_add(1);
        }
    });
}

fn age_label(prefix: &str, observed_at_ms: Option<i64>, now_ms: i64) -> String {
    observed_at_ms.map_or_else(
        || format!("{prefix}=N/A"),
        |observed| {
            format!(
                "{prefix}={:.1}s",
                now_ms.saturating_sub(observed).max(0) as f64 / 1_000.0
            )
        },
    )
}
