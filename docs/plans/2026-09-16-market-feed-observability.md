# Market Feed Observability V1 Implementation Plan

> **For Claude:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task.

**Goal:** Add typed connection-state tracing for the five Binance Liquidity feeds and make hourly observability archives reliably queryable.

**Architecture:** Binance transport exposes an optional post-handshake hook; `trading-runtime` owns a reusable per-feed state machine that emits `observability_event.v1` events with stable tags. Existing market payloads and reconnect behavior remain unchanged. Rotation is hardened independently in `trading-infra` and exposes additive health diagnostics.

**Tech Stack:** Rust, Tokio, `tracing`, serde JSONL, flate2 gzip, existing `trading-infra` observability and `trading-runtime` Liquidity services.

---

### Task 1: Establish a deterministic feed lifecycle contract

**Files:**
- Create: `crates/trading-runtime/src/liquidity_feed_observability.rs`
- Modify: `crates/trading-runtime/src/lib.rs`
- Test: `crates/trading-runtime/src/liquidity_feed_observability.rs`

**Step 1: Write the failing tests**

Add tests around a deterministic state object whose methods accept explicit timestamps:

```rust
#[test]
fn first_disconnect_degrades_and_fifth_failure_becomes_unavailable() {
    let mut state = FeedLifecycleState::new(1_000);
    state.connected(1_100);
    let first = state.disconnected(2_000, 1_000);
    assert_eq!(first.transition, Some(FeedTransition::Degraded));
    let fifth = (2..=5)
        .map(|attempt| state.disconnected(2_000 + attempt * 1_000, 1_000))
        .last()
        .unwrap();
    assert_eq!(fifth.transition, Some(FeedTransition::Unavailable));
}

#[test]
fn successful_handshake_recovers_with_outage_duration() {
    let mut state = FeedLifecycleState::new(1_000);
    state.connected(1_000);
    state.disconnected(2_000, 1_000);
    let recovered = state.connected(7_000);
    assert_eq!(recovered.transition, Some(FeedTransition::Recovered));
    assert_eq!(recovered.outage_duration_ms, Some(5_000));
}
```

Also cover initial healthy, repeated failures without duplicate lifecycle transitions, 30-second unavailable threshold, periodic summaries, and stopped.

**Step 2: Run the focused test and verify RED**

Run:

```bash
cargo test -p trading-runtime liquidity_feed_observability -- --nocapture
```

Expected: FAIL because the module and lifecycle types do not exist.

**Step 3: Implement the minimal state machine**

Implement typed `MarketFeed`, `FeedTransition`, `FeedLifecycleState`, and deterministic transition results. Keep emission separate from transition math so tests require no global tracing subscriber.

**Step 4: Add the observability adapter**

Create `FeedObserver` that binds a feed descriptor, symbol, sanitized endpoint ID, and `ModuleContext`. Convert transition results into stable `feed.*` events with structured fields.

**Step 5: Run the focused tests and verify GREEN**

Run the same focused command. Expected: all feed lifecycle tests PASS.

**Step 6: Commit**

```bash
git add crates/trading-runtime/src/liquidity_feed_observability.rs crates/trading-runtime/src/lib.rs
git commit -m "feat: add typed market feed lifecycle observation"
```

### Task 2: Signal successful WebSocket handshakes from transport

**Files:**
- Modify: `crates/trading-infra/src/websocket_transport.rs`
- Modify: `crates/trading-infra/src/binance_ws.rs`
- Modify: `crates/trading-infra/src/binance_depth.rs`
- Test: relevant inline tests in the same files

**Step 1: Write a failing hook test**

Extract a minimal, optional `ConnectionEstablishedHook` contract and test that invoking the post-connect boundary increments a test counter exactly once. Verify that an absent hook is a no-op.

**Step 2: Run the focused tests and verify RED**

```bash
cargo test -p trading-infra connection_established_hook -- --nocapture
```

Expected: FAIL because the hook contract does not exist.

**Step 3: Implement the minimal hook**

Add a cloneable hook backed by an `Arc<dyn Fn() + Send + Sync>`. Invoke it immediately after `connect_binance_websocket` succeeds in the futures market, depth, aggTrade, bookTicker, and liquidation subscription functions.

**Step 4: Preserve caller compatibility**

Keep existing public subscription functions as wrappers using no hook. Add explicitly named observed variants for Liquidity runtime use so unrelated callers and schemas do not change.

**Step 5: Run infra tests**

```bash
cargo test -p trading-infra connection_established_hook -- --nocapture
cargo test -p trading-infra binance_ws -- --nocapture
cargo test -p trading-infra binance_depth -- --nocapture
```

Expected: PASS.

**Step 6: Commit**

```bash
git add crates/trading-infra/src/websocket_transport.rs crates/trading-infra/src/binance_ws.rs crates/trading-infra/src/binance_depth.rs
git commit -m "feat: expose Binance websocket handshake hooks"
```

### Task 3: Wire all five Liquidity feeds to the observer

**Files:**
- Modify: `crates/trading-runtime/src/liquidity_ingest.rs`
- Modify: `crates/trading-runtime/src/liquidity_driver.rs`
- Test: `crates/trading-runtime/src/liquidity_ingest.rs`
- Test: `tests/architecture_boundaries.rs`

**Step 1: Write failing wiring tests**

Add a table-driven test asserting that the five feed descriptors are exactly:

```rust
[
    MarketFeed::Futures,
    MarketFeed::Depth,
    MarketFeed::AggTrade,
    MarketFeed::BookTicker,
    MarketFeed::Liquidation,
]
```

Add an architecture assertion that each `run_*_stream` receives a `FeedObserver` and uses an observed subscription variant.

**Step 2: Run tests and verify RED**

```bash
cargo test -p trading-runtime feed_observer -- --nocapture
cargo test --test architecture_boundaries market_feed_observability -- --nocapture
```

Expected: FAIL because the five stream loops are not wired.

**Step 3: Wire the observer without changing reconnect policy**

Instantiate five observers from the current process identity and Liquidity policy. Pass one observer to each stream loop. On handshake call `connected`; on return/error call `disconnected`; before sleeping call `reconnect_scheduled`. Keep the existing exponential backoff values unchanged.

**Step 4: Add deterministic failure classification**

Classify timeout, TLS EOF, peer close, dispatch/channel close, parse/protocol, and unknown failures. Preserve the full redacted error chain in the event.

**Step 5: Verify focused runtime and architecture tests**

Run the commands from Step 2. Expected: PASS.

**Step 6: Commit**

```bash
git add crates/trading-runtime/src/liquidity_ingest.rs crates/trading-runtime/src/liquidity_driver.rs tests/architecture_boundaries.rs
git commit -m "feat: trace all Binance Liquidity feed lifecycles"
```

### Task 4: Harden hourly archive publication

**Files:**
- Modify: `crates/trading-infra/src/observability.rs`
- Test: `crates/trading-infra/src/observability.rs`
- Test: `crates/trading-infra/tests/observability_protocol.rs`

**Step 1: Write the failing rotation tests**

Add deterministic tests that:

- write an event in hour A and an event in hour B;
- verify hour A exists as a valid `.jsonl.gz`;
- query and recover both events;
- inject publication failure and verify `.jsonl.finalizing` retains the only copy;
- verify concurrent recovery cannot interfere with a live rotation.

**Step 2: Run and verify RED**

```bash
cargo test -p trading-infra observability_rotation -- --nocapture
```

Expected: at least the missing-archive/diagnostic test FAILS against the current writer.

**Step 3: Isolate rotation behind a deterministic writer component**

Extract hour selection and active-file finalization so tests provide explicit event hours. Serialize publication with `RotationLock`, gzip to a temporary file, sync and verify it, atomically publish it, then remove the finalizing source.

**Step 4: Record additive rotation health**

Extend `ObservabilityHealthSnapshot` with serde-defaulted archive count, last rotation timestamp/path, and last rotation error. Update the writer after success or failure without changing existing health readers.

**Step 5: Extend doctor checks**

Report missing expected archives and rotation errors. Never mark an active writer healthy solely because its queue is empty.

**Step 6: Run rotation and protocol tests**

```bash
cargo test -p trading-infra observability_rotation -- --nocapture
cargo test -p trading-infra --test observability_protocol -- --nocapture
```

Expected: PASS with valid gzip query coverage.

**Step 7: Commit**

```bash
git add crates/trading-infra/src/observability.rs crates/trading-infra/tests/observability_protocol.rs
git commit -m "fix: retain verified hourly observability archives"
```

### Task 5: End-to-end fault and compatibility verification

**Files:**
- Modify: `crates/trading-runtime/src/liquidity_feed_observability.rs` only if a verified test exposes a defect
- Modify: `crates/trading-infra/src/observability.rs` only if a verified test exposes a defect
- Test: `crates/trading-runtime/tests/market_feed_observability.rs`

**Step 1: Add a local fault-sequence integration test**

Drive a fake sequence without external network access:

```text
connected → TLS EOF → reconnect scheduled → repeated failure → unavailable → connected
```

Assert ordered lifecycle codes, stable feed tags, attempt counts, outage duration, session/run correlation, and absence of sensitive URL query data.

**Step 2: Verify the integration test fails before final wiring corrections**

```bash
cargo test -p trading-runtime --test market_feed_observability -- --nocapture
```

Expected: FAIL until all event fields and ordering match the contract.

**Step 3: Make the smallest correction required**

Do not alter reconnect delays, event payloads, engine state, or research schemas.

**Step 4: Run focused verification**

```bash
cargo test -p trading-runtime --test market_feed_observability -- --nocapture
cargo test -p trading-runtime liquidity_ingest -- --nocapture
cargo test -p trading-infra --test observability_protocol -- --nocapture
cargo test --test architecture_boundaries -- --nocapture
```

Expected: PASS.

**Step 5: Run complete verification**

```bash
cargo fmt --all -- --check
cargo check --workspace --all-targets
cargo test --workspace
```

Expected: all commands exit 0.

**Step 6: Inspect the diff and runtime contract**

```bash
git status --short
git diff --check
git diff --stat main...HEAD
```

Confirm no generated research data, model artifacts, or market schemas changed.

**Step 7: Commit**

```bash
git add crates/trading-runtime/tests/market_feed_observability.rs
git commit -m "test: verify market feed observability lifecycle"
```
