# Market Feed Observability V1 Design

## Objective

Extend the existing Binance market-data infrastructure with typed, queryable connection telemetry for the five feeds used by Liquidity: `futures`, `depth`, `aggTrade`, `bookTicker`, and `liquidation`. The change must reuse existing transports, timestamps, sequence facts, session identity, and observability storage. It must not alter market-data payloads, pricing calculations, research schemas, or trading behavior.

## Scope

This phase covers connection and data-source observability only:

- WebSocket handshake, disconnect, reconnect, unavailable, recovery, and stop transitions.
- Stable feed tags and sanitized endpoint identity.
- Connection duration, outage duration, retry count, backoff, and error classification.
- Correlation with the existing process `session_id` and `run_id`.
- Reliable hourly JSONL gzip archival and diagnostics for missing rotations.
- Integration from Binance transport through the Liquidity runtime.

Scientific-computation instrumentation is deliberately deferred to the next phase. This phase provides the source identity and health facts that computation spans will reference.

## Existing Infrastructure Reused

- `trading-infra` continues to own WebSocket transport and the post-handshake boundary.
- `trading-runtime` continues to own reconnect policy and live mutable state.
- The existing `observability_event.v1`, `ModuleContext`, queue, redaction, error aggregation, query, follow, doctor, and retention machinery remain authoritative.
- Existing Binance event payloads already carry exchange and local receive times; no payload duplication is added to logs.
- The launcher-provided `TRADING_SESSION_ID` remains the cross-process correlation key.

## Architecture

### Transport hook

Add a narrow connection hook to the Binance subscription functions. The hook fires immediately after a successful WebSocket handshake and before the read loop. It carries no business payload and has no dependency on runtime code.

The transport hook is optional so existing transport tests and non-Liquidity callers retain compatible behavior during migration.

### Runtime feed state machine

Add one reusable runtime state machine instantiated once for each feed. Each instance owns a typed descriptor and a `ModuleContext` with stable fields:

- `source=binance-public-ws`
- `feed=futures|depth|agg_trade|book_ticker|liquidation`
- `market=futures`
- `symbol` or pair from the Liquidity policy
- `endpoint_id`, containing only a sanitized host/path identity

State transitions are driven by real transport boundaries, not message frequency:

1. Construction emits registered and started.
2. Successful handshake emits healthy on first connection.
3. The first disconnect emits degraded immediately.
4. A scheduled retry emits recovering with attempt and backoff.
5. Five consecutive failures or 30 seconds without a successful handshake emits unavailable once.
6. A later handshake emits recovered with outage duration and attempt count.
7. Shutdown emits stopped.

This avoids treating a quiet liquidation market as a dead connection.

Repeated failures do not emit repeated lifecycle transitions. A bounded summary is emitted at most once per 60 seconds and again on recovery.

### Event contract

Feed events retain `observability_event.v1` and use stable event codes:

- `feed.connected`
- `feed.degraded`
- `feed.reconnect_scheduled`
- `feed.unavailable`
- `feed.recovered`
- `feed.stopped`

Fields include `feed`, `source`, `market`, `endpoint_id`, `attempt`, `connected_duration_ms`, `outage_duration_ms`, `backoff_ms`, `error_class`, `error_chain`, and aggregate failure counts when applicable. Sensitive URL query parameters and credentials never enter events.

Lifecycle transitions are INFO/WARN and are never debug-sampled. Per-message observations remain outside INFO and are not introduced in this phase.

## Rotation Reliability

Hourly rotation must publish a verified gzip before an active file is replaced or retention runs. Rotation is serialized with the existing directory lock. Health snapshots gain additive rotation diagnostics:

- `rotated_archives`
- `last_rotation_at`
- `last_archive_path`
- `last_rotation_error`

`trace doctor` reports an unhealthy state when a writer has crossed an hour boundary without a verified archive, or when finalizing/temporary artifacts remain incomplete. Existing health readers remain compatible through serde defaults.

## Failure Semantics

- Observability must never block a market-data thread on disk or queue pressure.
- A failed event enqueue increments the existing drop counters.
- A rotation failure keeps the recoverable source artifact and records the error; it never deletes the only copy.
- Connection errors are classified without hiding the full redacted error chain.
- Observability failure does not change reconnect timing or market-data admission rules.

## Testing

- Unit-test the feed state machine with deterministic timestamps.
- Verify initial connect, first disconnect, unavailable threshold, recovery, aggregation, and stop transitions.
- Verify that a quiet but connected liquidation feed remains healthy.
- Test that all five Liquidity stream launch sites have stable feed tags.
- Test the transport hook at the post-handshake boundary without requiring Binance network access.
- Reproduce hourly rotation with deterministic hour values; verify the old events are readable from gzip.
- Inject archive publication failure and verify the only source log remains recoverable.
- Run focused infra/runtime tests, architecture tests, formatting, workspace check, and workspace tests.

## Acceptance Criteria

For any Liquidity session, a trace query can identify which of the five feeds disconnected, when it disconnected, its retry history, when it became unavailable, and when it recovered. A quiet liquidation feed is never marked unavailable solely because no liquidation occurred. After an hourly boundary, the previous hour remains queryable from a verified gzip archive. No market-data schema, scientific result, or runtime decision changes.
