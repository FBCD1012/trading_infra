//! One socket owner keeps control frames live even while business dispatch waits.
use std::{
    fmt,
    sync::atomic::{AtomicU64, Ordering},
    time::Duration,
};

use anyhow::{Context, ensure};
use chrono::{DateTime, Utc};
use futures_util::{SinkExt, StreamExt};
use tokio::{
    io::{AsyncRead, AsyncWrite},
    sync::{mpsc, oneshot},
    task::JoinHandle,
    time::{Instant, sleep_until, timeout},
};
use tokio_tungstenite::{WebSocketStream, tungstenite::Message};

use super::ConnectionEstablishedHook;

static NEXT_CONNECTION: AtomicU64 = AtomicU64::new(1);

#[derive(Debug, Clone, Copy)]
pub struct HeartbeatSettings {
    pub interval: Duration,
    pub pong_timeout: Duration,
    pub write_timeout: Duration,
    pub message_queue_capacity: usize,
}

impl Default for HeartbeatSettings {
    fn default() -> Self {
        Self {
            interval: Duration::from_secs(20),
            pong_timeout: Duration::from_secs(10),
            write_timeout: Duration::from_secs(3),
            message_queue_capacity: 1024,
        }
    }
}

impl HeartbeatSettings {
    pub fn from_env() -> anyhow::Result<Self> {
        let defaults = Self::default();
        Ok(Self {
            interval: Duration::from_millis(env_number(
                "TRADING_WS_HEARTBEAT_INTERVAL_MS",
                defaults.interval.as_millis() as u64,
            )?),
            pong_timeout: Duration::from_millis(env_number(
                "TRADING_WS_PONG_TIMEOUT_MS",
                defaults.pong_timeout.as_millis() as u64,
            )?),
            write_timeout: Duration::from_millis(env_number(
                "TRADING_WS_CONTROL_WRITE_TIMEOUT_MS",
                defaults.write_timeout.as_millis() as u64,
            )?),
            message_queue_capacity: usize::try_from(env_number(
                "TRADING_WS_MESSAGE_QUEUE_CAPACITY",
                defaults.message_queue_capacity as u64,
            )?)
            .context("WebSocket message queue capacity is out of range")?,
        })
    }

    pub fn validate(&self, idle_timeout: Duration) -> anyhow::Result<()> {
        ensure!(
            !self.interval.is_zero() && self.interval <= Duration::from_secs(60),
            "WebSocket heartbeat interval must be in (0, 60s]"
        );
        ensure!(
            !self.pong_timeout.is_zero() && self.pong_timeout < self.interval,
            "WebSocket Pong timeout must be positive and shorter than heartbeat interval"
        );
        ensure!(
            !self.write_timeout.is_zero() && self.write_timeout <= self.pong_timeout,
            "WebSocket control write timeout must be positive and no longer than Pong timeout"
        );
        ensure!(
            (1..=65_536).contains(&self.message_queue_capacity),
            "WebSocket message queue capacity must be in 1..=65536"
        );
        ensure!(
            !idle_timeout.is_zero() && idle_timeout <= Duration::from_secs(86_400),
            "WebSocket idle timeout must be in (0, 24h]"
        );
        Ok(())
    }
}

fn env_number(name: &str, default: u64) -> anyhow::Result<u64> {
    match std::env::var(name) {
        Ok(value) => value
            .parse()
            .with_context(|| format!("invalid {name}: expected unsigned integer")),
        Err(std::env::VarError::NotPresent) => Ok(default),
        Err(std::env::VarError::NotUnicode(_)) => {
            anyhow::bail!("invalid {name}: expected unsigned integer")
        }
    }
}

#[derive(Debug)]
pub enum WebSocketTransportError {
    HeartbeatTimeout,
    ReceiveQueueOverflow { capacity: usize },
    WriteTimeout,
    IdleTimeout,
    OwnerStopped,
}

impl fmt::Display for WebSocketTransportError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::HeartbeatTimeout => write!(f, "WebSocket heartbeat Pong timeout"),
            Self::ReceiveQueueOverflow { capacity } => write!(
                f,
                "WebSocket receive queue overflow (capacity={capacity}); generation invalidated"
            ),
            Self::WriteTimeout => write!(f, "WebSocket control write timeout"),
            Self::IdleTimeout => write!(f, "WebSocket idle timeout"),
            Self::OwnerStopped => write!(f, "WebSocket transport owner stopped"),
        }
    }
}
impl std::error::Error for WebSocketTransportError {}

#[derive(Debug, Clone)]
pub enum WebSocketTransportEvent {
    PingSent {
        ping_id: u64,
    },
    PongReceived {
        ping_id: u64,
        rtt_us: u64,
    },
    UnmatchedPong,
    ServerPingAnswered,
    HeartbeatTimeout {
        last_frame_age_ms: u64,
        last_business_age_ms: Option<u64>,
    },
    ReceiveQueueOverflow {
        capacity: usize,
    },
    WriteTimeout,
    IdleTimeout,
}

#[derive(Debug)]
pub struct ReceivedWebSocketMessage {
    pub message: Message,
    /// Timestamp at socket read, not after waiting in a business channel.
    pub received_at: DateTime<Utc>,
}

pub struct HeartbeatWebSocket {
    messages: mpsc::Receiver<ReceivedWebSocketMessage>,
    terminal: oneshot::Receiver<anyhow::Result<()>>,
    task: JoinHandle<()>,
    stopped: bool,
    drain_on_close: bool,
}

impl HeartbeatWebSocket {
    pub fn new<S>(
        socket: WebSocketStream<S>,
        idle_timeout: Duration,
        settings: HeartbeatSettings,
        hook: Option<ConnectionEstablishedHook>,
    ) -> anyhow::Result<Self>
    where
        S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
    {
        settings.validate(idle_timeout)?;
        let (sender, messages) = mpsc::channel(settings.message_queue_capacity);
        let (completion, terminal) = oneshot::channel();
        let task = tokio::spawn(async move {
            let result = run_owner(socket, sender, idle_timeout, settings, hook).await;
            let _ = completion.send(result);
        });
        Ok(Self {
            messages,
            terminal,
            task,
            stopped: false,
            drain_on_close: false,
        })
    }

    pub async fn next_message(&mut self) -> anyhow::Result<Option<ReceivedWebSocketMessage>> {
        if self.stopped {
            return Ok(if self.drain_on_close {
                self.messages.recv().await
            } else {
                None
            });
        }
        tokio::select! {
            biased;
            result = &mut self.terminal => {
                self.stopped = true;
                owner_result(result)?;
                self.drain_on_close = true;
                Ok(self.messages.recv().await)
            }
            message = self.messages.recv() => {
                if message.is_none() {
                    self.stopped = true;
                    owner_result((&mut self.terminal).await)?;
                    self.drain_on_close = true;
                }
                Ok(message)
            }
        }
    }

    /// Business backpressure must not hide a heartbeat failure indefinitely.
    pub async fn dispatch<T>(&mut self, sender: &mpsc::Sender<T>, value: T) -> anyhow::Result<()> {
        if self.stopped {
            if self.drain_on_close {
                return sender
                    .send(value)
                    .await
                    .map_err(|_| anyhow::anyhow!("WebSocket downstream dispatch channel closed"));
            }
            anyhow::bail!("WebSocket stream ended while dispatching");
        }
        tokio::select! {
            biased;
            result = &mut self.terminal => {
                self.stopped = true;
                owner_result(result)?;
                self.drain_on_close = true;
                sender.send(value).await.map_err(|_| anyhow::anyhow!("WebSocket downstream dispatch channel closed"))
            }
            permit = sender.reserve() => {
                permit.map_err(|_| anyhow::anyhow!("WebSocket downstream dispatch channel closed"))?.send(value);
                Ok(())
            }
        }
    }
}

impl Drop for HeartbeatWebSocket {
    fn drop(&mut self) {
        self.task.abort();
    }
}

fn owner_result(
    result: Result<anyhow::Result<()>, oneshot::error::RecvError>,
) -> anyhow::Result<()> {
    result.map_err(|_| WebSocketTransportError::OwnerStopped)?
}

fn observe(hook: &Option<ConnectionEstablishedHook>, event: WebSocketTransportEvent) {
    if let Some(hook) = hook {
        hook.observe_transport(&event);
    }
}

async fn write_control<S>(
    socket: &mut WebSocketStream<S>,
    message: Message,
    settings: HeartbeatSettings,
    hook: &Option<ConnectionEstablishedHook>,
) -> anyhow::Result<()>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    match timeout(settings.write_timeout, socket.send(message)).await {
        Ok(result) => result.context("WebSocket control frame write failed"),
        Err(_) => {
            observe(hook, WebSocketTransportEvent::WriteTimeout);
            Err(WebSocketTransportError::WriteTimeout.into())
        }
    }
}

async fn run_owner<S>(
    mut socket: WebSocketStream<S>,
    sender: mpsc::Sender<ReceivedWebSocketMessage>,
    idle_timeout: Duration,
    settings: HeartbeatSettings,
    hook: Option<ConnectionEstablishedHook>,
) -> anyhow::Result<()>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    let connection = NEXT_CONNECTION.fetch_add(1, Ordering::Relaxed);
    let mut ping_id = 0_u64;
    let mut next_ping = Instant::now() + settings.interval;
    let mut pending: Option<(Vec<u8>, Instant, u64)> = None;
    let mut last_frame = Instant::now();
    let mut last_business: Option<Instant> = None;
    loop {
        let pong_deadline = pending
            .as_ref()
            .map_or(next_ping, |(_, sent, _)| *sent + settings.pong_timeout);
        tokio::select! {
            biased;
            _ = sender.closed() => return Ok(()),
            _ = sleep_until(pong_deadline), if pending.is_some() => {
                observe(&hook, WebSocketTransportEvent::HeartbeatTimeout {
                    last_frame_age_ms: last_frame.elapsed().as_millis() as u64,
                    last_business_age_ms: last_business.map(|value| value.elapsed().as_millis() as u64),
                });
                return Err(WebSocketTransportError::HeartbeatTimeout.into());
            }
            _ = sleep_until(last_frame + idle_timeout) => {
                observe(&hook, WebSocketTransportEvent::IdleTimeout);
                return Err(WebSocketTransportError::IdleTimeout.into());
            }
            _ = sleep_until(next_ping), if pending.is_none() => {
                ping_id = ping_id.wrapping_add(1);
                let mut payload = connection.to_be_bytes().to_vec();
                payload.extend_from_slice(&ping_id.to_be_bytes());
                write_control(&mut socket, Message::Ping(payload.clone()), settings, &hook).await?;
                pending = Some((payload, Instant::now(), ping_id));
                next_ping = Instant::now() + settings.interval;
                observe(&hook, WebSocketTransportEvent::PingSent { ping_id });
            }
            message = socket.next() => {
                let Some(message) = message else { return Ok(()); };
                let message = message.context("WebSocket transport read failed")?;
                last_frame = Instant::now();
                match message {
                    Message::Ping(payload) => {
                        write_control(&mut socket, Message::Pong(payload), settings, &hook).await?;
                        observe(&hook, WebSocketTransportEvent::ServerPingAnswered);
                    }
                    Message::Pong(payload) => {
                        if let Some((expected, sent, id)) = &pending {
                            if expected == &payload {
                                let event = WebSocketTransportEvent::PongReceived { ping_id: *id, rtt_us: sent.elapsed().as_micros() as u64 };
                                pending = None;
                                observe(&hook, event);
                            } else { observe(&hook, WebSocketTransportEvent::UnmatchedPong); }
                        } else { observe(&hook, WebSocketTransportEvent::UnmatchedPong); }
                    }
                    Message::Close(_) => return Ok(()),
                    Message::Text(_) | Message::Binary(_) => {
                        last_business = Some(last_frame);
                        let value = ReceivedWebSocketMessage { message, received_at: Utc::now() };
                        match sender.try_send(value) {
                            Ok(()) => {}
                            Err(mpsc::error::TrySendError::Closed(_)) => return Ok(()),
                            Err(mpsc::error::TrySendError::Full(_)) => {
                                observe(&hook, WebSocketTransportEvent::ReceiveQueueOverflow { capacity: settings.message_queue_capacity });
                                return Err(WebSocketTransportError::ReceiveQueueOverflow { capacity: settings.message_queue_capacity }.into());
                            }
                        }
                    }
                    _ => {}
                }
            }
        }
    }
}

#[cfg(test)]
mod tests;
