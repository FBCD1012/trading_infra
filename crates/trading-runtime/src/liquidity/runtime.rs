use std::io::{self, Write};
use std::net::SocketAddr;

use anyhow::Context;
use tokio::sync::{broadcast, watch};

use crate::{
    config::Config,
    liquidity::{
        display::{format_liquidity_market_context, format_wall_v2_event, format_wall_v2_frame},
        service::{
            self, FeedLatencySnapshot, LiquidityApiEventV1, LiquidityEngine, LiquidityEngineHandle,
            LiquidityEngineSnapshot, LiquidityEventKind,
        },
    },
};
use trading_core::liquidity_wall_v2::{LiquidityApiEventV2, LiquidityApiSnapshotV2};

pub async fn print_liquidity_once(config: Config) -> anyhow::Result<()> {
    let snapshot = LiquidityEngine::snapshot_once_detailed(config, 0).await?;
    println!("{}", format_liquidity_market_context(&snapshot));
    println!("[流动性墙 V2] 单次快照不启动增量墙引擎，无法判断墙生命周期；请使用 --watch");
    Ok(())
}

pub async fn watch_liquidity(config: Config, interval_ms: u64) -> anyhow::Result<()> {
    let handle = LiquidityEngine::start(config, interval_ms).await?;
    run_text_watch(handle).await
}

pub async fn print_liquidity_json_once(config: Config) -> anyhow::Result<()> {
    let snapshot = LiquidityEngine::snapshot_once(config).await?;
    println!(
        "{}",
        serde_json::to_string_pretty(&snapshot)
            .context("failed to serialize liquidity snapshot")?
    );
    Ok(())
}

pub async fn watch_liquidity_json_stream(config: Config, interval_ms: u64) -> anyhow::Result<()> {
    let handle = LiquidityEngine::start(config, interval_ms).await?;
    run_wall_v2_json_stream_watch(handle).await
}

pub async fn watch_liquidity_latency_json_stream(
    config: Config,
    interval_ms: u64,
) -> anyhow::Result<()> {
    let handle = LiquidityEngine::start(config, interval_ms).await?;
    run_latency_json_stream_watch(handle).await
}

pub async fn serve_liquidity(
    config: Config,
    bind: SocketAddr,
    interval_ms: u64,
) -> anyhow::Result<()> {
    let handle = LiquidityEngine::start(config, interval_ms).await?;
    service::http::serve(handle, bind).await
}

async fn run_text_watch(handle: LiquidityEngineHandle) -> anyhow::Result<()> {
    let mut snapshot_rx: watch::Receiver<LiquidityEngineSnapshot> = handle.subscribe_snapshots();
    let mut wall_rx: watch::Receiver<LiquidityApiSnapshotV2> = handle.subscribe_wall_v2_snapshots();
    let mut wall_event_rx = handle.subscribe_wall_v2_events();
    let _screen_guard = TerminalScreenGuard::enter()?;
    let mut market = snapshot_rx.borrow().clone();
    let mut walls = handle.latest_wall_v2_snapshot();
    let mut health_tick = tokio::time::interval(std::time::Duration::from_millis(500));
    health_tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let mut latest_event: Option<LiquidityApiEventV2> = None;

    render_dashboard(&market, &walls, latest_event.as_ref())?;
    loop {
        tokio::select! {
            result = snapshot_rx.changed() => {
                result.context("liquidity market snapshot channel closed")?;
                market = snapshot_rx.borrow_and_update().clone();
            }
            result = wall_rx.changed() => {
                result.context("liquidity Wall V2 snapshot channel closed")?;
            }
            _ = health_tick.tick() => {}
            result = wall_event_rx.recv() => match result {
                Ok(event) => latest_event = Some(event),
                Err(broadcast::error::RecvError::Lagged(_)) => continue,
                Err(broadcast::error::RecvError::Closed) => {
                    anyhow::bail!("liquidity Wall V2 event channel closed");
                }
            }
        }
        walls = handle.latest_wall_v2_snapshot();
        render_dashboard(&market, &walls, latest_event.as_ref())?;
    }
}

async fn run_wall_v2_json_stream_watch(handle: LiquidityEngineHandle) -> anyhow::Result<()> {
    let mut event_rx = handle.subscribe_wall_v2_events();
    loop {
        match event_rx.recv().await {
            Ok(event) => println!(
                "{}",
                serde_json::to_string(&event).context("serialize Wall V2 event")?
            ),
            Err(broadcast::error::RecvError::Lagged(_)) => continue,
            Err(broadcast::error::RecvError::Closed) => {
                anyhow::bail!("liquidity Wall V2 event channel closed");
            }
        }
    }
}

async fn run_latency_json_stream_watch(handle: LiquidityEngineHandle) -> anyhow::Result<()> {
    let mut event_rx = handle.subscribe_events();

    loop {
        match event_rx.recv().await {
            Ok(event) => {
                if !is_latency_event(&event) {
                    continue;
                }
                println!(
                    "{}",
                    serde_json::to_string(&event).context("failed to serialize liquidity event")?
                );
            }
            Err(broadcast::error::RecvError::Lagged(_)) => continue,
            Err(broadcast::error::RecvError::Closed) => {
                anyhow::bail!("liquidity watch event channel closed");
            }
        }
    }
}

fn render_dashboard(
    market: &LiquidityEngineSnapshot,
    walls: &LiquidityApiSnapshotV2,
    latest_event: Option<&LiquidityApiEventV2>,
) -> anyhow::Result<()> {
    let transition = latest_event
        .map(format_wall_v2_event)
        .unwrap_or_else(|| "[墙状态变化] 尚无新事件".to_string());
    render_watch_frame(&format!(
        "{}\n{}{}\n{}",
        format_latency_banner(market),
        format_liquidity_market_context(market),
        format_wall_v2_frame(walls),
        transition,
    ))
}

fn is_latency_event(event: &LiquidityApiEventV1) -> bool {
    matches!(
        event.kind,
        LiquidityEventKind::LatencyUpdated
            | LiquidityEventKind::BookTickerUpdated
            | LiquidityEventKind::ExecutionSignalInvalidated
    )
}

fn format_latency_banner(snapshot: &LiquidityEngineSnapshot) -> String {
    let latency = &snapshot.latency;
    let grade = if latency.is_execution_grade {
        "EXEC_OK"
    } else {
        "EXEC_BLOCKED"
    };
    format!(
        "【行情时效】{} event_age={} orderbook_age={} signal_age={} freshest={}",
        grade,
        format_optional_ms(latency.max_event_age_ms()),
        format_optional_ms(latency.max_orderbook_age_ms),
        format_optional_ms(snapshot.signal_age_ms),
        latency
            .freshest
            .as_ref()
            .map(format_feed_latency)
            .unwrap_or_else(|| "N/A".to_string())
    )
}

fn format_feed_latency(feed: &FeedLatencySnapshot) -> String {
    format!(
        "{:?}:event_age={} receive_delta={} queue={} processing={} receive_to_complete={}",
        feed.feed,
        format_optional_ms(feed.event_age_ms()),
        format_optional_ms(feed.feed_latency_ms),
        format_optional_ms(
            feed.timing_v2
                .as_ref()
                .and_then(|timing| timing.queue_delay_ms)
        ),
        feed.timing_v2
            .as_ref()
            .and_then(|timing| timing.processing_latency_us)
            .map(|us| format!("{us}us"))
            .unwrap_or_else(|| "N/A".into()),
        format_optional_ms(feed.timing_v2.as_ref().and_then(|_| feed.engine_latency_ms)),
    )
}

fn format_optional_ms(value: Option<i64>) -> String {
    value
        .map(|value| format!("{value}ms"))
        .unwrap_or_else(|| "N/A".to_string())
}

struct TerminalScreenGuard;

impl TerminalScreenGuard {
    fn enter() -> anyhow::Result<Self> {
        let mut stdout = io::stdout();
        write!(stdout, "\x1B[?1049h\x1B[?25l\x1B[2J\x1B[H").map_err(anyhow::Error::from)?;
        stdout.flush().map_err(anyhow::Error::from)?;
        Ok(Self)
    }
}

impl Drop for TerminalScreenGuard {
    fn drop(&mut self) {
        let mut stdout = io::stdout();
        let _ = write!(stdout, "\x1B[?25h\x1B[?1049l");
        let _ = stdout.flush();
    }
}

fn render_watch_frame(frame: &str) -> anyhow::Result<()> {
    let mut stdout = io::stdout();
    write!(stdout, "\x1B[H\x1B[J{frame}").map_err(anyhow::Error::from)?;
    stdout.flush().map_err(anyhow::Error::from)?;
    Ok(())
}
