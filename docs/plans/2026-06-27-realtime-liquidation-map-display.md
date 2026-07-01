# Realtime Liquidation Map Display Implementation Plan

> **For Claude:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task.

**Goal:** Calculate and cache the estimated liquidation map on realtime liquidity updates, show it in heartbeat, and emit throttled material-change notices.

**Architecture:** Keep estimation pure in `src/liquidation_map.rs`, runtime cache/orchestration in `src/app/liquidation_map.rs`, and text rendering in `src/app/display.rs`. The cached map is observational and never feeds Alpha decisions.

**Tech Stack:** Rust, Tokio, chrono, serde, existing liquidity event stream and Alpha runtime.

---

### Task 1: Material change policy

**Files:**
- Modify: `src/app/liquidation_map.rs`
- Test: `src/app/tests.rs`

1. Write failing tests for unchanged maps, dominant-band movement, amount changes, and five-second throttling.
2. Run focused tests and confirm RED.
3. Add a pure comparison result and runtime display state.
4. Run focused tests and confirm GREEN.

### Task 2: Realtime cache refresh

**Files:**
- Modify: `src/app.rs`
- Modify: `src/app/bootstrap.rs`
- Modify: `src/app/runtime.rs`
- Modify: `src/app/liquidation_map.rs`
- Test: `src/app/tests.rs`

1. Write a failing test that a liquidity update refreshes `latest_estimated_liquidation_map` without an Alpha hit.
2. Run the test and confirm RED.
3. Add cache fields and refresh the map from every accepted liquidity event.
4. Keep Alpha snapshot attachment using the same estimator and inputs.
5. Run focused tests and confirm GREEN.

### Task 3: Heartbeat and change display

**Files:**
- Modify: `src/app/display.rs`
- Modify: `src/app/runtime.rs`
- Test: `src/app/tests.rs`

1. Write failing heartbeat and change-line formatting tests.
2. Run the tests and confirm RED.
3. Append the latest compact map to heartbeat and emit `[清算地图]` only for material changes allowed by the throttle.
4. Run focused tests and confirm GREEN.

### Task 4: Verification

1. Run `cargo fmt`.
2. Run `cargo fmt --check`.
3. Run `cargo test --lib estimated_liquidation_map_`.
4. Run `cargo test -q`.
5. Confirm strategy behavior is unchanged and only observation/display behavior changed.
