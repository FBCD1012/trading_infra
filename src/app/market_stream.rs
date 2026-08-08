use std::time::Instant;

use tokio::{sync::mpsc, time::Duration};
use tracing::{debug, warn};

use super::concise_error;
use crate::exchange::binance_ws::{
    FUTURES_MARKET_STREAM_IDLE_TIMEOUT, MarketStreamMessage, SPOT_MARKET_STREAM_IDLE_TIMEOUT,
    combined_stream_url, subscribe_market_stream,
};

pub(super) const DEFAULT_FUTURES_WS_BASES: &[&str] = &["wss://fstream.binance.com/market"];
pub(super) const DEFAULT_SPOT_WS_BASES: &[&str] = &[
    "wss://stream.binance.com:443",
    "wss://data-stream.binance.vision",
];

pub(super) fn market_stream_urls(
    env_base: Option<String>,
    default_bases: &[&str],
    streams: &[String],
) -> Vec<String> {
    let bases: Vec<String> = match env_base {
        Some(base) if !base.trim().is_empty() => vec![base],
        _ => default_bases
            .iter()
            .map(|base| (*base).to_string())
            .collect(),
    };
    bases
        .into_iter()
        .map(|base| combined_stream_url(&base, streams))
        .collect()
}

pub(super) fn format_stream_urls_for_log(urls: &[String]) -> String {
    urls.join(" | ")
}

pub(super) async fn run_market_stream_with_reconnect(
    urls: Vec<String>,
    sender: mpsc::Sender<MarketStreamMessage>,
    is_futures: bool,
    quiet_startup: bool,
    proxy_url: Option<String>,
) {
    if urls.is_empty() {
        warn!("market websocket has no endpoints configured");
        return;
    }
    let mut failures = 0_u32;
    let mut url_index = 0_usize;
    loop {
        let url = urls[url_index % urls.len()].clone();
        let connected_for = Instant::now();
        let idle_timeout = if is_futures {
            FUTURES_MARKET_STREAM_IDLE_TIMEOUT
        } else {
            SPOT_MARKET_STREAM_IDLE_TIMEOUT
        };
        let result = subscribe_market_stream(
            url.clone(),
            sender.clone(),
            is_futures,
            idle_timeout,
            proxy_url.as_deref(),
        )
        .await;
        if connected_for.elapsed() >= Duration::from_secs(30) {
            failures = 0;
            url_index = 0;
        } else {
            url_index = (url_index + 1) % urls.len();
        }
        failures = failures.saturating_add(1);
        let delay = market_stream_reconnect_delay_for_attempt(failures);
        let reason = match result {
            Ok(()) => format!("连接关闭；端点={url}"),
            Err(err) => format!("{}；端点={url}", concise_error(&err)),
        };
        let stream_label = if is_futures {
            "合约K线"
        } else {
            "现货K线"
        };
        let stale_note = if is_futures {
            "数据可能变旧"
        } else {
            "现货确认可能变旧"
        };
        if quiet_startup {
            debug!(
                "{} websocket disconnected: {}; {}; {}",
                stream_label,
                reason,
                cn_reconnect_delay(delay),
                stale_note
            );
        } else {
            warn!(
                "{} websocket disconnected: {}; {}",
                if is_futures { "futures" } else { "spot" },
                reason,
                en_reconnect_delay(delay)
            );
        }
        if !delay.is_zero() {
            tokio::time::sleep(delay).await;
        }
    }
}

pub(super) fn market_stream_reconnect_delay_for_attempt(attempt: u32) -> Duration {
    match attempt {
        0 | 1 => Duration::ZERO,
        2 => Duration::from_secs(1),
        3 => Duration::from_secs(2),
        _ => Duration::from_secs(5),
    }
}

fn cn_reconnect_delay(delay: Duration) -> String {
    if delay.is_zero() {
        "立即重连".to_string()
    } else {
        format!("{}秒后重连", delay.as_secs())
    }
}

fn en_reconnect_delay(delay: Duration) -> String {
    if delay.is_zero() {
        "reconnecting immediately".to_string()
    } else {
        format!("reconnecting in {}s", delay.as_secs())
    }
}
