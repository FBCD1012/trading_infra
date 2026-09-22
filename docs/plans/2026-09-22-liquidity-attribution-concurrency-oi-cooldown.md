# Liquidity Attribution Concurrency and OI Cooldown Implementation Plan

> **For Claude:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task.

**Goal:** Move pure depth-delta row construction onto a bounded two-thread pool with deterministic ordered commit, and make Open Interest refresh honor the shared Binance REST gateway's persisted HTTP 418 cooldown.

**Architecture:** The existing ordered analysis worker remains the sole owner of mutable Wall, behavior-window, recorder, and publication state. It submits immutable row-building jobs to a bounded compute pool and commits completed results by source sequence and generation. OI refresh first reads typed gateway status and returns a zero-attempt cooldown outcome; runtime schedulers suppress further refreshes until the advertised deadline.

**Tech Stack:** Rust 2024, `std::sync::mpsc`, Tokio, Reqwest, Serde, existing Observability compute timers and generation admission.

---

### Task 1: Add a bounded ordered-result attribution pool

**Files:**
- Create: `crates/trading-runtime/src/liquidity_delta_compute_pool.rs`
- Modify: `crates/trading-runtime/src/lib.rs`
- Test: `crates/trading-runtime/src/liquidity_delta_compute_pool.rs`

**Step 1: Write the failing tests**

Add unit tests proving that two jobs intentionally completing in reverse order are drained in sequence order, that an old-generation completion is reported stale, and that a full bounded submission queue returns immediately with an explicit saturation result.

**Step 2: Run the focused tests and verify RED**

Run: `cargo test -p trading-runtime liquidity_delta_compute_pool -- --nocapture`

Expected: FAIL because the module and pool types do not exist.

**Step 3: Implement the minimal pool**

Create typed `DeltaComputeJob`, `DeltaComputeResult`, and `DeltaComputePool` values. Use two named worker threads, bounded `SyncSender` input/output queues, monotonic source sequence numbers, generation identity, and a `BTreeMap` reorder buffer. The worker function receives only owned immutable calculation input and never accesses live state. Expose nonblocking `try_submit`, `drain_ready_in_order`, `in_flight`, and `shutdown` operations.

**Step 4: Run the focused tests and verify GREEN**

Run: `cargo test -p trading-runtime liquidity_delta_compute_pool -- --nocapture`

Expected: PASS with reverse completion committed in source order and no blocking on saturation.

**Step 5: Commit**

```bash
git add crates/trading-runtime/src/liquidity_delta_compute_pool.rs crates/trading-runtime/src/lib.rs
git commit -m "feat: add ordered concurrent delta compute pool"
```

### Task 2: Route pure row construction through the pool

**Files:**
- Modify: `crates/trading-runtime/src/liquidity_depth_delta.rs`
- Modify: `crates/trading-runtime/src/liquidity_depth_analysis.rs`
- Modify: `crates/trading-runtime/src/liquidity_depth_analysis_delta.rs`
- Modify: `crates/trading-runtime/src/liquidity_driver.rs`
- Modify: `crates/trading-runtime/src/liquidity_depth_analysis_tests.rs`
- Test: `crates/trading-runtime/src/liquidity_task_timing_tests.rs`

**Step 1: Write the failing integration tests**

Add tests that enqueue two covered depth intervals whose compute hooks complete in reverse order and assert that behavior facts are committed in source order. Add a reset test that completes old-generation work after reset and asserts no stale publication. Add an injected 400ms row-build wait and assert that a lightweight ordered control task completes while the compute worker is waiting.

**Step 2: Run tests and verify RED**

Run: `cargo test -p trading-runtime liquidity_depth_analysis_tests liquidity_task_timing_tests -- --nocapture`

Expected: FAIL because `delta.tick` still constructs rows synchronously on the ordered worker.

**Step 3: Extract compact immutable execution evidence**

Change the row-builder API to accept the depth input plus a compact vector of trades whose exchange times intersect the attribution interval. Select evidence by reverse exchange-time scan with early termination; do not clone the full 20,000-row rolling buffer.

**Step 4: Submit computation and commit in order**

Give `DepthAnalysisState` a pool. `delta.tick` must first drain ready results, validate generation, and commit consecutive sequences; then submit newly covered pending intervals until the bounded in-flight limit is reached. Move only row construction off-thread. Keep behavior-window mutation, recorder enqueue, publication, diagnostic completion, and maintenance scheduling in the existing ordered commit method.

**Step 5: Add completion wakeups and failure semantics**

Create a small Tokio notification channel in `liquidity_driver.rs`. A completed pool job notifies the driver, which offers a lightweight `TaskKind::Tick` to the ordered worker. Queue saturation, worker panic, channel closure, or an unrecoverable sequence gap invalidates the current generation instead of skipping data. Reset discards queued and completed old-generation work.

**Step 6: Add observability fields**

Record `delta.compute.submit`, `delta.compute.row_build`, `delta.compute.complete`, and `delta.compute.commit` with sequence, generation, event ID, submit age, compute wall/CPU time, reorder wait, in-flight count, and stale-result count. Preserve the existing task trace nesting for ordered stages.

**Step 7: Run focused tests and verify GREEN**

Run: `cargo test -p trading-runtime liquidity_depth_analysis -- --nocapture`

Run: `cargo test -p trading-runtime liquidity_task_timing -- --nocapture`

Expected: PASS; injected 400ms work is isolated to the compute worker and source order remains stable.

**Step 8: Commit**

```bash
git add crates/trading-runtime/src/liquidity_depth_delta.rs crates/trading-runtime/src/liquidity_depth_analysis.rs crates/trading-runtime/src/liquidity_depth_analysis_delta.rs crates/trading-runtime/src/liquidity_driver.rs crates/trading-runtime/src/liquidity_depth_analysis_tests.rs crates/trading-runtime/src/liquidity_task_timing_tests.rs
git commit -m "fix: parallelize delta rows with ordered commit"
```

### Task 3: Add typed shared-gateway status access

**Files:**
- Modify: `crates/trading-infra/src/binance_rest_gateway.rs`
- Modify: `crates/trading-infra/src/binance_rest.rs`
- Test: `crates/trading-infra/src/binance_rest.rs`

**Step 1: Write the failing tests**

Start a local test gateway whose status contains `cooldown_reason=http_418` and a future `cooldown_until_ms`. Assert that `BinanceRestClient::gateway_status()` decodes the typed status without calling an upstream Binance path.

**Step 2: Run the focused test and verify RED**

Run: `cargo test -p trading-infra gateway_status -- --nocapture`

Expected: FAIL because the client has no typed status method and `SharedGatewayStatus` is not deserializable.

**Step 3: Implement typed status access**

Derive `Deserialize` for `SharedGatewayStatus` and caller statistics. Add `BinanceRestClient::gateway_status()` that requests only the validated local `/v1/status` endpoint with the configured timeout. Do not fall back to a direct Binance request when the local gateway is configured.

**Step 4: Run the focused test and verify GREEN**

Run: `cargo test -p trading-infra gateway_status -- --nocapture`

Expected: PASS.

**Step 5: Commit**

```bash
git add crates/trading-infra/src/binance_rest_gateway.rs crates/trading-infra/src/binance_rest.rs
git commit -m "feat: expose typed Binance gateway status"
```

### Task 4: Suppress OI upstream requests during HTTP 418 cooldown

**Files:**
- Modify: `crates/trading-runtime/src/open_interest.rs`
- Modify: `crates/trading-runtime/src/liquidity_driver.rs`
- Modify: `crates/trading-runtime/src/app/runtime.rs`
- Test: `crates/trading-runtime/src/open_interest.rs`
- Test: `crates/trading-runtime/src/app/tests/runtime_data.rs`

**Step 1: Write the failing tests**

Add a fake local gateway with an active future cooldown. Assert that refresh returns `attempts=0`, `error_kind=IpBanned`, and `retry_not_before` equal to the gateway deadline while the upstream OI hit counter remains zero. Add a scheduler test proving repeated timer ticks before the deadline create no new refresh. Add an expiry test proving exactly one probe becomes eligible after the deadline.

**Step 2: Run the focused tests and verify RED**

Run: `cargo test -p trading-runtime open_interest -- --nocapture`

Expected: FAIL because every timer tick currently starts an OI request and cooldown is classified only from a generic local 503 string.

**Step 3: Add cooldown outcome semantics**

Extend internal `OiRefreshOutcome` with `retry_not_before` and a cooldown marker. Before `/openInterest`, read gateway status. For a future HTTP 418 deadline, return a zero-attempt outcome with a clear redacted message. Update `OpenInterestFeedState::apply` so repeated cooldown observations do not increment ordinary consecutive failure counts; freshness and availability remain unchanged.

**Step 4: Gate both schedulers**

Track `oi_retry_not_before` in the Liquidity driver and standalone App runtime. Timer ticks before the deadline do nothing. Add a small fixed safety margin to the first eligible recovery probe, keep the existing single-in-flight guard, and clear the deadline only after a successful point or a newer gateway status.

**Step 5: Run the focused tests and verify GREEN**

Run: `cargo test -p trading-runtime open_interest -- --nocapture`

Run: `cargo test -p trading-runtime app::tests::runtime_data -- --nocapture`

Expected: PASS with zero upstream OI requests during cooldown and exactly one eligible recovery probe.

**Step 6: Commit**

```bash
git add crates/trading-runtime/src/open_interest.rs crates/trading-runtime/src/liquidity_driver.rs crates/trading-runtime/src/app/runtime.rs crates/trading-runtime/src/app/tests/runtime_data.rs
git commit -m "fix: honor Binance IP cooldown in OI refresh"
```

### Task 5: Regression and architecture verification

**Files:**
- Modify only if a verification failure reveals a defect in the preceding implementation.

**Step 1: Format**

Run: `cargo fmt --all -- --check`

Expected: PASS.

**Step 2: Run affected crates**

Run: `cargo test -p trading-infra`

Run: `cargo test -p trading-runtime`

Expected: PASS.

**Step 3: Run workspace checks**

Run: `cargo check --workspace --all-targets`

Run: `cargo test --workspace`

Expected: PASS without schema, architecture, or launcher regressions.

**Step 4: Review the diff and runtime contract**

Run: `git diff --check`

Run: `git status --short`

Confirm that no market-data freshness gate, model logic, persisted research data, CLI contract, or launcher behavior changed. Do not start a live collector.

**Step 5: Commit any verification-only correction and prepare integration**

```bash
git add <only-files-changed-by-the-correction>
git commit -m "test: verify concurrent attribution and OI cooldown"
```
