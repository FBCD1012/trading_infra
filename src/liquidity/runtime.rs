use std::io::{self, Write};
use std::net::SocketAddr;

use anyhow::Context;
use tokio::sync::{broadcast, watch};

use crate::{
    config::Config,
    liquidity::{
        display::{format_liquidity_map, format_liquidity_watch_frame},
        service::{
            self, FeedLatencySnapshot, LiquidityApiEventV1, LiquidityEngine, LiquidityEngineHandle,
            LiquidityEngineSnapshot, LiquidityEventKind,
        },
    },
};

pub async fn print_liquidity_once(config: Config) -> anyhow::Result<()> {
    let snapshot = LiquidityEngine::snapshot_once_detailed(config, 0).await?;
    println!("{}", format_liquidity_map(&snapshot.symbol, &snapshot.map));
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
    run_json_stream_watch(handle, false).await
}

pub async fn watch_liquidity_latency_json_stream(
    config: Config,
    interval_ms: u64,
) -> anyhow::Result<()> {
    let handle = LiquidityEngine::start(config, interval_ms).await?;
    run_json_stream_watch(handle, true).await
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
    let _screen_guard = TerminalScreenGuard::enter()?;

    render_snapshot(snapshot_rx.borrow().clone())?;
    loop {
        snapshot_rx
            .changed()
            .await
            .context("liquidity watch snapshot channel closed")?;
        render_snapshot(snapshot_rx.borrow().clone())?;
    }
}

async fn run_json_stream_watch(
    handle: LiquidityEngineHandle,
    latency_only: bool,
) -> anyhow::Result<()> {
    let mut event_rx = handle.subscribe_events();

    loop {
        match event_rx.recv().await {
            Ok(event) => {
                if latency_only && !is_latency_event(&event) {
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

fn render_snapshot(snapshot: LiquidityEngineSnapshot) -> anyhow::Result<()> {
    let active_signal = snapshot
        .pinned_high_signal
        .as_ref()
        .map(|signal| (signal.message.as_str(), &signal.snapshot_map));
    let body = format_liquidity_watch_frame(
        &snapshot.symbol,
        &snapshot.map,
        snapshot.refresh_ms,
        snapshot.generated_at,
        active_signal,
    );
    render_watch_frame(&format!("{}\n{}", format_latency_banner(&snapshot), body))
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
        "【延迟】{} total={} orderbook_age={} signal_age={} freshest={}",
        grade,
        format_optional_ms(latency.max_total_latency_ms),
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
        "{:?}:feed={} engine={} total={}",
        feed.feed,
        format_optional_ms(feed.feed_latency_ms),
        format_optional_ms(feed.engine_latency_ms),
        format_optional_ms(feed.total_latency_ms),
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
