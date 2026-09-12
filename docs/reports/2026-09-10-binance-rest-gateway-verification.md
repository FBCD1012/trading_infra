# Binance Futures REST Gateway V1 Verification

Date: 2026-09-12
Branch: `codex/binance-rest-gateway-v1`
Status: implementation verified in an isolated worktree; not deployed to the active runtime

## Delivered behavior

- High-frequency trade and depth acquisition remains on WebSocket.
- Every Binance Futures REST call in `BinanceRestClient` can use one localhost gateway.
- Canonical request identity provides exact-key request coalescing and TTL caching.
- Different-key upstream calls pass through one priority scheduler. AggTrade recovery and depth resync precede current price, OI, kline, and historical research work already waiting in the queue.
- One configurable shared weight budget is consumed immediately before an upstream request. Cache hits do not consume budget. The default is 1,200 internal weight units per minute and can be changed with `BINANCE_REST_WEIGHT_LIMIT_PER_MINUTE`.
- HTTP 429 and 418 create one monotonic shared cooldown. `Retry-After` is honored and a later response cannot shorten an existing deadline.
- The status endpoint exposes cooldown, queue depth, active keys, cache size, consumed weight, weight limit, and budget-window start.
- The service accepts only allowlisted Futures endpoints and binds only to loopback.
- AggTrade WebSocket gaps retain the first missing trade ID and recover with `fromId`; recovered events are merged by ID and event time without hiding the gap behind later live events.
- Path RAW V2 persists pending recovery state, accepts a recovered boundary during the 30-second grace period, and records an explicit untrainable reason after the deadline.
- Path input fails closed when the upstream source is not execution-grade.
- The Path launcher starts and health-checks the gateway before the liquidity runtime, injects its local URL, and cleans up only a gateway process that it owns.

## Verification evidence

- `cargo test -p trading-infra --test binance_rest_gateway`: 5 passed.
- `cargo test -p trading-infra --test binance_rest_gateway_service`: 3 passed, including shared-cache/418 behavior and local pre-upstream weight blocking.
- `cargo test -p trading-infra binance_rest::tests`: 11 passed.
- `cargo test -p trading-runtime`: 716 passed.
- Focused Path source, recovery, launcher, and runtime tests passed during implementation.
- `cargo test --workspace`: passed, including all crate and documentation tests.
- `cargo fmt --all -- --check`: passed.
- Shell syntax checks passed for both gateway and Path launchers.
- A test-only directory collision exposed by the full workspace run was fixed by adding process and sequence identity; the complete workspace run then passed.

## Operational boundaries

- This remains research infrastructure. It does not turn Path pressure into a trading signal or calibrated return probability.
- Shared cooldown and minute-budget counters are process-local and reset when the gateway process restarts. Path pending-recovery state is durable across its own restart.
- The weight units are deliberately conservative internal admission costs, not a claim that Binance assigns the same exchange weight to every parameter combination. The hard protection remains the shared 429/418 cooldown.
- The scheduler serializes upstream REST dispatch to make priority deterministic and prevent independent callers from producing bursts. WebSocket processing is independent of this queue.
- The active runtime in `/Users/dongqing/trading_system` was not stopped, replaced, or restarted during verification.

## Operator configuration

- `BINANCE_REST_GATEWAY_URL`: local gateway URL used by runtime clients.
- `BINANCE_REST_GATEWAY_BIND`: loopback bind address; default `127.0.0.1:18787`.
- `BINANCE_REST_WEIGHT_LIMIT_PER_MINUTE`: shared internal minute budget; default `1200`.
- `BINANCE_FUTURES_REST`: upstream Futures REST base URL.

Promotion should occur only after merging this branch, building the release binaries in the main checkout, and observing live Future OOS recovery and rate-limit telemetry without restarting unrelated services.
