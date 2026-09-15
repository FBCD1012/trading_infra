# Local observability contract

Every executable installs `trading_infra::observability` once and keeps the returned
`ObservabilityGuard` alive until process shutdown. Events are written to a compact terminal stream
and to `logs/observability/*.jsonl`; closed hourly files are gzip-compressed. The logs are diagnostic
evidence only and must never be used as training input or model facts.

## Operator commands

```text
trading_system trace status [--session ID] [--json]
trading_system trace follow [--session ID]
trading_system trace query [--session ID] [--run ID] [--module NAME]
                           [--window ID] [--event ID] [--event-code CODE] [--since RFC3339]
                           [--until RFC3339] [--limit N] [--json]
trading_system trace doctor [--json]
```

All commands accept `--directory`; its default is `logs/observability`.

To temporarily capture per-event TRACE for at most 15 minutes, start the target process with
`TRADING_TRACE_MODULES=module-a,module-b` and `TRADING_TRACE_DURATION_SECS=900`. Longer requests are
clamped to 900 seconds. DEBUG is sampled once per module/event/symbol per second by default.

## New module template

```rust,ignore
let observability = init_process_observability("service-name")?;
let module = observability.module(ModuleDescriptor::new(
    "module-name",
    ObservabilityLayer::Compute,
    env!("CARGO_PKG_VERSION"),
    ModuleKind::Calculator,
));
module.health(HealthState::Healthy, "dependencies ready");

// For each calculation:
tracing::debug!(
    event_code = "compute.started",
    module = "module-name",
    symbol = "BTCUSDT",
    window_id = %window_id,
    phase = "freeze",
    "calculation started"
);
```

The observed module emits `registered`, `started`, and `stopped` automatically. The owner must emit
`healthy`, `degraded`, `unavailable`, and `recovered` on real state transitions. Calculators must add
`compute.started`, `compute.completed` with `latency_ms`, or `compute.rejected` with
`rejection_reason`.

Market events include `source`, `feed`, `sequence_id`, `source_time_ms`, `receive_time_ms`, and
`age_ms`. Research persistence includes `dataset_id`, `model_id` when applicable,
`protocol_version`, and `build_sha`. Errors use `error_chain`; secrets, authentication values, and
sensitive URL query parameters are redacted before either output channel.

## Review checklist

- The executable uses `init_process_observability` and retains its guard.
- Every long-lived owner declares `ModuleDescriptor` and carries a `ModuleContext`.
- INFO is emitted only for lifecycle/state changes; repeated summaries use DEBUG.
- Hot paths never perform file I/O and never wait for the observability queue.
- Rejection events state the exact gate and do not copy business payloads into logs.
- Tests cover unhealthy, recovery, rejection, and correlation identities.
- New direct `println!`/`eprintln!` calls are not added outside explicit display code.

Legacy text logs remain during one migration cycle. The Path RAW launcher propagates one
`TRADING_SESSION_ID` and keeps observability persistence enabled, but does not start `trace follow`
or print observability events in the business terminal. Operators can run the trace CLI explicitly
from another terminal when diagnosis is required. One Ctrl-C terminates every process owned by the
Path RAW launcher; the shared machine-level Binance REST gateway remains resident.
