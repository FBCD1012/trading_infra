use std::{sync::Arc, time::Duration};

use anyhow::{Context, ensure};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpStream,
    time::timeout,
};
use tokio_tungstenite::{
    MaybeTlsStream, WebSocketStream, client_async_tls_with_config, connect_async,
    tungstenite::{client::IntoClientRequest, handshake::client::Response, http::Uri},
};

const PROXY_CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
const PROXY_RESPONSE_LIMIT: usize = 8 * 1024;

mod heartbeat;
pub use heartbeat::{
    HeartbeatSettings, HeartbeatWebSocket, ReceiveQueuePolicy, ReceivedWebSocketMessage,
    WebSocketTransportError, WebSocketTransportEvent,
};

type TransportEventCallback = Arc<dyn Fn(&WebSocketTransportEvent) + Send + Sync>;

#[derive(Clone)]
pub struct ConnectionEstablishedHook {
    callback: Arc<dyn Fn() + Send + Sync>,
    transport_callback: Option<TransportEventCallback>,
}

impl ConnectionEstablishedHook {
    pub fn new(callback: impl Fn() + Send + Sync + 'static) -> Self {
        Self {
            callback: Arc::new(callback),
            transport_callback: None,
        }
    }

    pub fn notify(&self) {
        (self.callback)();
    }

    pub fn with_transport_observer(
        mut self,
        callback: impl Fn(&WebSocketTransportEvent) + Send + Sync + 'static,
    ) -> Self {
        self.transport_callback = Some(Arc::new(callback));
        self
    }

    /// Forward measured transport evidence without changing business freshness.
    pub fn observe_transport(&self, event: &WebSocketTransportEvent) {
        if let Some(callback) = &self.transport_callback {
            callback(event);
        }
    }
}

pub(crate) fn notify_connection_established(hook: Option<&ConnectionEstablishedHook>) {
    if let Some(hook) = hook {
        hook.notify();
    }
}

pub async fn connect_binance_websocket(
    url: &str,
    proxy_url: Option<&str>,
) -> anyhow::Result<(WebSocketStream<MaybeTlsStream<TcpStream>>, Response)> {
    connect_websocket("Binance", url, proxy_url).await
}

/// The raw connect API stays compatible for clients with their own protocol
/// owner. Binance public feeds opt into this autonomous, bounded control owner.
pub async fn connect_binance_websocket_with_heartbeat(
    url: &str,
    proxy_url: Option<&str>,
    idle_timeout: Duration,
    hook: Option<&ConnectionEstablishedHook>,
) -> anyhow::Result<HeartbeatWebSocket> {
    let settings = HeartbeatSettings::from_env()?;
    connect_binance_websocket_with_heartbeat_settings(url, proxy_url, idle_timeout, settings, hook)
        .await
}

pub async fn connect_binance_websocket_with_heartbeat_settings(
    url: &str,
    proxy_url: Option<&str>,
    idle_timeout: Duration,
    settings: HeartbeatSettings,
    hook: Option<&ConnectionEstablishedHook>,
) -> anyhow::Result<HeartbeatWebSocket> {
    settings.validate(idle_timeout)?;
    let (socket, _) = connect_binance_websocket(url, proxy_url).await?;
    HeartbeatWebSocket::new(socket, idle_timeout, settings, hook.cloned())
}

pub async fn connect_websocket(
    service: &str,
    url: &str,
    proxy_url: Option<&str>,
) -> anyhow::Result<(WebSocketStream<MaybeTlsStream<TcpStream>>, Response)> {
    let Some(proxy_url) = proxy_url.filter(|value| !value.trim().is_empty()) else {
        return connect_async(url)
            .await
            .with_context(|| format!("failed to connect {service} websocket directly"));
    };

    let request = url
        .into_client_request()
        .with_context(|| format!("invalid {service} websocket URL"))?;
    let target_host = request
        .uri()
        .host()
        .with_context(|| format!("{service} websocket URL has no host"))?;
    let target_port = request.uri().port_u16().unwrap_or(443);
    let proxy = parse_http_proxy(proxy_url)?;

    let mut stream = timeout(
        PROXY_CONNECT_TIMEOUT,
        TcpStream::connect((proxy.host.as_str(), proxy.port)),
    )
    .await
    .with_context(|| format!("timed out connecting {service} to HTTP proxy"))?
    .with_context(|| format!("failed to connect {service} HTTP proxy {proxy_url}"))?;
    stream.set_nodelay(true)?;

    let connect_request = format!(
        "CONNECT {target_host}:{target_port} HTTP/1.1\r\nHost: {target_host}:{target_port}\r\nProxy-Connection: Keep-Alive\r\n\r\n"
    );
    timeout(
        PROXY_CONNECT_TIMEOUT,
        stream.write_all(connect_request.as_bytes()),
    )
    .await
    .with_context(|| format!("timed out writing {service} proxy CONNECT request"))??;

    let response = read_connect_response(&mut stream).await?;
    validate_connect_response(&response)?;

    client_async_tls_with_config(request, stream, None, None)
        .await
        .with_context(|| format!("failed {service} websocket TLS handshake through HTTP proxy"))
}

#[derive(Debug, PartialEq, Eq)]
struct HttpProxy {
    host: String,
    port: u16,
}

fn parse_http_proxy(value: &str) -> anyhow::Result<HttpProxy> {
    let uri: Uri = value.parse().context("invalid Binance proxy URL")?;
    ensure!(
        uri.scheme_str() == Some("http"),
        "Binance websocket proxy must use http:// (HTTP CONNECT)"
    );
    let host = uri.host().context("Binance proxy URL has no host")?;
    Ok(HttpProxy {
        host: host.to_string(),
        port: uri.port_u16().unwrap_or(80),
    })
}

async fn read_connect_response(stream: &mut TcpStream) -> anyhow::Result<Vec<u8>> {
    let mut response = Vec::with_capacity(256);
    let mut byte = [0_u8; 1];
    while response.len() < PROXY_RESPONSE_LIMIT {
        timeout(PROXY_CONNECT_TIMEOUT, stream.read_exact(&mut byte))
            .await
            .context("timed out waiting for Binance proxy CONNECT response")??;
        response.push(byte[0]);
        if response.ends_with(b"\r\n\r\n") {
            return Ok(response);
        }
    }
    anyhow::bail!("Binance proxy CONNECT response exceeded 8 KiB")
}

fn validate_connect_response(response: &[u8]) -> anyhow::Result<()> {
    let text = std::str::from_utf8(response).context("Binance proxy returned non-UTF8 headers")?;
    let status_line = text
        .lines()
        .next()
        .context("Binance proxy returned no status line")?;
    let status = status_line
        .split_whitespace()
        .nth(1)
        .context("Binance proxy returned malformed status line")?;
    ensure!(
        status == "200",
        "Binance proxy CONNECT rejected tunnel: {status_line}"
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };

    use super::*;

    #[test]
    fn connection_established_hook_runs_exactly_once_per_notification() {
        let calls = Arc::new(AtomicUsize::new(0));
        let observed = Arc::clone(&calls);
        let hook = ConnectionEstablishedHook::new(move || {
            observed.fetch_add(1, Ordering::Relaxed);
        });

        notify_connection_established(Some(&hook));

        assert_eq!(calls.load(Ordering::Relaxed), 1);
    }

    #[test]
    fn absent_connection_established_hook_is_a_no_op() {
        notify_connection_established(None);
    }

    #[test]
    fn parses_local_http_proxy() {
        assert_eq!(
            parse_http_proxy("http://127.0.0.1:7897").unwrap(),
            HttpProxy {
                host: "127.0.0.1".into(),
                port: 7897,
            }
        );
    }

    #[test]
    fn rejects_proxy_connect_failure() {
        let error = validate_connect_response(b"HTTP/1.1 502 Bad Gateway\r\n\r\n")
            .expect_err("non-200 CONNECT must fail");
        assert!(error.to_string().contains("502 Bad Gateway"));
    }
}
