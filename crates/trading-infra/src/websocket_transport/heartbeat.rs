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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReceiveQueuePolicy {
    /// Preserve the legacy contract: invalidate the connection generation as
    /// soon as the bounded dispatch queue cannot accept another frame.
    FailClosed,
    /// Apply bounded TCP backpressure. This is reserved for durable ingestion,
    /// where the tape writer is the backlog owner and dropping is forbidden.
    Backpressure,
}

#[derive(Debug, Clone, Copy)]
pub struct HeartbeatSettings {
    pub interval: Duration,
    pub pong_timeout: Duration,
    pub write_timeout: Duration,
    pub message_queue_capacity: usize,
    /// Maximum number of immediately-ready business frames processed before
    /// cooperatively yielding to the consumer and control-plane tasks.
    pub fair_read_batch: usize,
    pub receive_queue_policy: ReceiveQueuePolicy,
}

impl Default for HeartbeatSettings {
    fn default() -> Self {
        Self {
            interval: Duration::from_secs(20),
            pong_timeout: Duration::from_secs(10),
            write_timeout: Duration::from_secs(3),
            message_queue_capacity: 1024,
            fair_read_batch: 64,
            receive_queue_policy: ReceiveQueuePolicy::FailClosed,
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
            fair_read_batch: usize::try_from(env_number(
                "TRADING_WS_FAIR_READ_BATCH",
                defaults.fair_read_batch as u64,
            )?)
            .context("WebSocket fair read batch is out of range")?,
            receive_queue_policy: defaults.receive_queue_policy,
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
            (1..=4_096).contains(&self.fair_read_batch),
            "WebSocket fair read batch must be in 1..=4096"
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
    /// Monotonic, diagnostic-only progress. Never advances feed freshness.
    ReadProgress {
        connection_id: u64,
        timer_lateness_us: u64,
        business_frames: u64,
        business_bytes: u64,
        last_frame_age_ms: u64,
        last_business_age_ms: Option<u64>,
        max_business_gap_us: u64,
        queue_used: usize,
        queue_high_water: usize,
        queue_capacity: usize,
        backpressure_active: bool,
        backpressure_count: u64,
        backpressure_current_us: u64,
        backpressure_total_us: u64,
    },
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
    stop: Option<oneshot::Sender<()>>,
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
        let (stop, stop_rx) = oneshot::channel();
        let task = tokio::spawn(async move {
            let result = run_owner(socket, sender, idle_timeout, settings, hook, stop_rx).await;
            let _ = completion.send(result);
        });
        Ok(Self {
            messages,
            terminal,
            task,
            stop: Some(stop),
            stopped: false,
            drain_on_close: false,
        })
    }

    /// Stop reading the network while preserving every business frame already
    /// accepted by the socket owner. Callers then drain `next_message()` until
    /// it returns `None` before closing their durable generation.
    pub fn request_stop(&mut self) {
        if let Some(stop) = self.stop.take() {
            let _ = stop.send(());
        }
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

    /// Drain an already-buffered business frame without waiting. This is used
    /// by durable ingestion to enqueue a bounded batch before awaiting its disk
    /// commit, while the socket owner remains responsible for control frames.
    pub fn try_next_message(&mut self) -> anyhow::Result<Option<ReceivedWebSocketMessage>> {
        match self.messages.try_recv() {
            Ok(message) => Ok(Some(message)),
            Err(mpsc::error::TryRecvError::Empty) => Ok(None),
            Err(mpsc::error::TryRecvError::Disconnected) if self.stopped => Ok(None),
            Err(mpsc::error::TryRecvError::Disconnected) => {
                Err(WebSocketTransportError::OwnerStopped.into())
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
        self.request_stop();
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
    mut stop: oneshot::Receiver<()>,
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
    let mut ready_business_frames = 0_usize;
    let mut progress = ReadProgress::new();
    loop {
        let pong_deadline = pending
            .as_ref()
            .map_or(next_ping, |(_, sent, _)| *sent + settings.pong_timeout);
        tokio::select! {
            biased;
            _ = &mut stop => return Ok(()),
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
            _ = sleep_until(progress.next_sample) => {
                progress.emit(&hook, connection, &sender, last_frame, last_business);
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
                        progress.business_frame(last_frame, last_business, message.len());
                        last_business = Some(last_frame);
                        let value = ReceivedWebSocketMessage { message, received_at: Utc::now() };
                        match sender.try_send(value) {
                            Ok(()) => {
                                progress.observe_queue(&sender);
                                ready_business_frames += 1;
                                if ready_business_frames >= settings.fair_read_batch {
                                    ready_business_frames = 0;
                                    tokio::task::yield_now().await;
                                }
                            }
                            Err(mpsc::error::TrySendError::Closed(_)) => return Ok(()),
                            Err(mpsc::error::TrySendError::Full(value)) => {
                                if settings.receive_queue_policy == ReceiveQueuePolicy::FailClosed {
                                    observe(&hook, WebSocketTransportEvent::ReceiveQueueOverflow { capacity: settings.message_queue_capacity });
                                    return Err(WebSocketTransportError::ReceiveQueueOverflow { capacity: settings.message_queue_capacity }.into());
                                }
                                let mut queued = Some(value);
                                progress.begin_backpressure(&sender);
                                loop {
                                    let queued_pong_deadline = pending.as_ref().map_or(
                                        next_ping,
                                        |(_, sent, _)| *sent + settings.pong_timeout,
                                    );
                                    tokio::select! {
                                        biased;
                                        _ = &mut stop => {
                                            // The durable consumer is draining concurrently during
                                            // shutdown, so preserve the one frame held by the owner.
                                            sender.send(queued.take().unwrap()).await.map_err(|_| anyhow::anyhow!("WebSocket durable receive queue closed during shutdown"))?;
                                            return Ok(());
                                        }
                                        _ = sender.closed() => return Ok(()),
                                        permit = sender.reserve() => {
                                            permit.map_err(|_| anyhow::anyhow!("WebSocket durable receive queue closed"))?.send(queued.take().unwrap());
                                            progress.end_backpressure();
                                            progress.observe_queue(&sender);
                                            break;
                                        }
                                        _ = sleep_until(queued_pong_deadline), if pending.is_some() => {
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
                                        _ = sleep_until(progress.next_sample) => {
                                            progress.emit(&hook, connection, &sender, last_frame, last_business);
                                        }
                                    }
                                }
                            }
                        }
                    }
                    _ => {}
                }
            }
        }
    }
}

/// Fixed-rate telemetry only: no wall clocks, payload parsing, or admission rules.
struct ReadProgress {
    next_sample: Instant,
    business_frames: u64,
    business_bytes: u64,
    max_business_gap_us: u64,
    queue_high_water: usize,
    backpressure_since: Option<Instant>,
    backpressure_count: u64,
    backpressure_total_us: u64,
}

impl ReadProgress {
    fn new() -> Self {
        Self {
            next_sample: Instant::now() + Duration::from_secs(1),
            business_frames: 0,
            business_bytes: 0,
            max_business_gap_us: 0,
            queue_high_water: 0,
            backpressure_since: None,
            backpressure_count: 0,
            backpressure_total_us: 0,
        }
    }

    fn business_frame(&mut self, now: Instant, previous: Option<Instant>, bytes: usize) {
        self.business_frames = self.business_frames.saturating_add(1);
        self.business_bytes = self.business_bytes.saturating_add(bytes as u64);
        if let Some(previous) = previous {
            self.max_business_gap_us = self
                .max_business_gap_us
                .max(micros(now.duration_since(previous)));
        }
    }

    fn observe_queue<T>(&mut self, sender: &mpsc::Sender<T>) {
        self.queue_high_water = self
            .queue_high_water
            .max(sender.max_capacity() - sender.capacity());
    }

    fn begin_backpressure<T>(&mut self, sender: &mpsc::Sender<T>) {
        self.observe_queue(sender);
        self.backpressure_count = self.backpressure_count.saturating_add(1);
        self.backpressure_since = Some(Instant::now());
    }

    fn end_backpressure(&mut self) {
        if let Some(since) = self.backpressure_since.take() {
            self.backpressure_total_us = self
                .backpressure_total_us
                .saturating_add(micros(since.elapsed()));
        }
    }

    fn emit<T>(
        &mut self,
        hook: &Option<ConnectionEstablishedHook>,
        connection_id: u64,
        sender: &mpsc::Sender<T>,
        last_frame: Instant,
        last_business: Option<Instant>,
    ) {
        let now = Instant::now();
        let backpressure_current_us = self
            .backpressure_since
            .map_or(0, |t| micros(now.duration_since(t)));
        observe(
            hook,
            WebSocketTransportEvent::ReadProgress {
                connection_id,
                timer_lateness_us: micros(now.saturating_duration_since(self.next_sample)),
                business_frames: self.business_frames,
                business_bytes: self.business_bytes,
                last_frame_age_ms: now.duration_since(last_frame).as_millis() as u64,
                last_business_age_ms: last_business
                    .map(|t| now.duration_since(t).as_millis() as u64),
                max_business_gap_us: self.max_business_gap_us,
                queue_used: sender.max_capacity() - sender.capacity(),
                queue_high_water: self.queue_high_water,
                queue_capacity: sender.max_capacity(),
                backpressure_active: self.backpressure_since.is_some(),
                backpressure_count: self.backpressure_count,
                backpressure_current_us,
                backpressure_total_us: self
                    .backpressure_total_us
                    .saturating_add(backpressure_current_us),
            },
        );
        // Skip missed ticks, rather than producing a burst after a scheduler pause.
        self.next_sample = now + Duration::from_secs(1);
    }
}

fn micros(duration: Duration) -> u64 {
    u64::try_from(duration.as_micros()).unwrap_or(u64::MAX)
}

#[cfg(test)]
mod tests;
