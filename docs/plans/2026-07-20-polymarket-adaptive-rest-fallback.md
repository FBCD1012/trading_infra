# Polymarket Adaptive REST Fallback Implementation Plan

> **For Claude:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task.

**Goal:** Replace the all-assets one-second REST midpoint poll with a WebSocket-first, priority-aware, adaptive batch fallback.

**Architecture:** Add a pure `RestRefreshScheduler` inside the Polymarket collector. It ranks active 5m/15m assets ahead of next-period and target-price assets, suppresses REST for fresh WebSocket quotes, splits eligible assets into bounded batches, and adapts batch size after latency or failure. Runtime workers return request timestamps so REST results cannot overwrite quotes received from WebSocket after the request began.

**Tech Stack:** Rust 2024, Tokio channels/tasks, Reqwest, Serde configuration, existing in-module Rust tests.

---

### Task 1: Add adaptive REST configuration

**Files:**
- Modify: `src/config.rs`
- Modify: `config.yaml`

**Step 1: Write the failing configuration test**

Extend `config_defaults_cover_polymarket_probability_research` to assert:

```rust
assert_eq!(sample_config.polymarket.rest_batch_initial_size, 8);
assert_eq!(sample_config.polymarket.rest_batch_min_size, 4);
assert_eq!(sample_config.polymarket.rest_batch_max_size, 12);
assert_eq!(sample_config.polymarket.rest_max_concurrency, 2);
assert_eq!(sample_config.polymarket.rest_next_interval_ms, 3_000);
assert_eq!(sample_config.polymarket.rest_target_interval_ms, 7_500);
assert_eq!(sample_config.polymarket.rest_ws_fresh_ms, 1_500);
assert_eq!(sample_config.polymarket.rest_degraded_latency_ms, 2_000);
assert_eq!(sample_config.polymarket.rest_recovery_successes, 5);
```

**Step 2: Run the test to verify RED**

Run: `cargo test config_defaults_cover_polymarket_probability_research -- --nocapture`

Expected: compilation fails because the adaptive configuration fields do not exist.

**Step 3: Add minimal fields and defaults**

Add the fields above to `PolymarketConfig`, its `Default` implementation, default functions, and `config.yaml`. Keep `rest_midpoint_interval_ms` as the active-contract cadence for backward compatibility. Clamp invalid runtime combinations in scheduler construction rather than rejecting older configuration files.

**Step 4: Run the focused test**

Run: `cargo test config_defaults_cover_polymarket_probability_research -- --nocapture`

Expected: PASS.

### Task 2: Build the pure priority and adaptive batching scheduler

**Files:**
- Modify: `src/app/polymarket_probability.rs`

**Step 1: Write failing scheduler tests**

Add in-module tests:

```rust
#[test]
fn rest_scheduler_prioritizes_active_short_contracts_and_batches_them() { /* active 300/900 before future and target; batch <= 8 */ }

#[test]
fn rest_scheduler_skips_assets_with_fresh_websocket_quotes() { /* fresh websocket omitted; missing/rest/stale included */ }

#[test]
fn rest_scheduler_shrinks_after_degraded_result_and_recovers_gradually() { /* 8 -> 4 -> 5 after configured healthy streak */ }

#[test]
fn rest_scheduler_retries_only_failed_batch_after_backoff() { /* successful batch remains on cadence */ }
```

Use real `PolymarketAssetConfig` and `ProbabilityQuote` values. Do not mock HTTP.

**Step 2: Run tests to verify RED**

Run each new test with `cargo test <test_name> -- --nocapture`.

Expected: compilation fails because `RestRefreshScheduler` is missing.

**Step 3: Implement the scheduler**

Add private types:

```rust
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum RestPriority { ActiveDirectional, NextDirectional, Target }

struct RestBatchPlan { asset_ids: Vec<String>, requested_at_ms: i64 }

struct RestRefreshScheduler {
    batch_size: usize,
    healthy_successes: u64,
    in_flight: HashSet<String>,
    next_due_ms: HashMap<String, i64>,
    retry_count: HashMap<String, u32>,
    // clamped config values
}
```

Implement `plan_batches`, `mark_success`, `mark_failure`, and `replace_assets`. Sort by priority, contract end time, then asset ID for deterministic behavior. A quote with `source == "websocket"` and age below `rest_ws_fresh_ms` is ineligible. Failures reschedule only their asset IDs with bounded exponential backoff and deterministic millisecond jitter.

**Step 4: Run scheduler tests**

Run: `cargo test rest_scheduler_ -- --nocapture`

Expected: PASS.

### Task 3: Prevent stale REST responses from overwriting WebSocket quotes

**Files:**
- Modify: `src/app/polymarket_probability.rs`

**Step 1: Write the failing precedence test**

```rust
#[test]
fn rest_midpoint_does_not_replace_websocket_quote_newer_than_request() {
    // Insert a websocket quote received after request_started_at_ms.
    // Apply REST response and assert zero tape rows and websocket source retained.
}
```

Also add a positive test showing REST fills a missing quote.

**Step 2: Run the test to verify RED**

Run: `cargo test rest_midpoint_does_not_replace_websocket_quote_newer_than_request -- --nocapture`

Expected: FAIL because REST currently overwrites every existing quote.

**Step 3: Add request-time precedence**

Change the API to:

```rust
fn observe_rest_midpoints(
    &mut self,
    midpoints: Vec<RestMidpointQuote>,
    request_started_at_ms: i64,
    received_at_ms: i64,
) -> Vec<ProbabilityTapeRow>
```

Skip a midpoint when the current quote is WebSocket-sourced and its `received_at_ms` is greater than `request_started_at_ms`. Preserve the market and do not fabricate bid/ask/spread for accepted REST rows.

**Step 4: Run midpoint tests**

Run: `cargo test rest_midpoint_ -- --nocapture`

Expected: PASS.

### Task 4: Integrate bounded concurrent REST batch workers

**Files:**
- Modify: `src/app/polymarket_probability.rs`

**Step 1: Write failing batch-result isolation tests**

Add tests for the pure result handler showing that one failed batch increments failure state only for its requested IDs while another successful batch remains healthy.

**Step 2: Run tests to verify RED**

Run: `cargo test rest_batch_result_ -- --nocapture`

Expected: FAIL because batch result handling is missing.

**Step 3: Replace the single all-assets worker**

Replace `rest_refresh_in_flight: bool` with an in-flight batch count and an MPSC channel carrying:

```rust
struct RestBatchResult {
    asset_ids: Vec<String>,
    request_started_at_ms: i64,
    completed_at_ms: i64,
    result: anyhow::Result<Vec<RestMidpointQuote>>,
}
```

At each REST tick, request plans from the scheduler up to `rest_max_concurrency`. Spawn one Reqwest task per plan. On completion, apply accepted midpoint rows with request-time precedence, update adaptive state from elapsed latency, and aggregate failure class/count for the existing 30-second warning. On asset rotation, call `replace_assets` so expired retry state is discarded.

**Step 4: Run focused Polymarket tests**

Run: `cargo test polymarket_probability -- --nocapture`

Expected: PASS.

### Task 5: Verify behavior and compatibility

**Files:**
- Verify only

**Step 1: Format**

Run: `cargo fmt --check`

Expected: PASS.

**Step 2: Run configuration and Polymarket tests**

Run: `cargo test polymarket -- --nocapture`

Expected: PASS.

**Step 3: Run the full suite**

Run: `cargo test`

Expected: all non-ignored tests pass.

**Step 4: Review the diff**

Confirm only adaptive REST configuration, scheduler/runtime integration, tests, and plan documents changed for this task. Confirm live Alpha and XPA thresholds are untouched.
