# Aggregate Trade Gap Recovery Implementation Plan

> **For Claude:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task.

**Goal:** Preserve and exhaustively recover the first missing Binance aggregate-trade ID range so Path Structure can backfill transient feed gaps without weakening quality gates.

**Architecture:** A deterministic cursor in `trading-runtime` separates the contiguous ID frontier from the newest observed WebSocket ID. REST recovery pages advance only the contiguous frontier, and recently received recovery rows remain temporarily visible in the existing snapshot protocol.

**Tech Stack:** Rust, Tokio, Reqwest, Axum, Cargo tests.

---

### Task 1: Continuous aggregate-trade cursor

**Files:**
- Modify: `crates/trading-runtime/src/liquidity_driver_policy.rs`

1. Add failing tests for a WebSocket ID jump, a newer event arriving before recovery, and paginated contiguous recovery.
2. Run the focused runtime tests and confirm the cursor API is missing.
3. Implement the minimal cursor with `observe_live_id`, `observe_recovered_ids`, `next_expected_id`, and `has_gap`.
4. Run the focused tests and confirm they pass.

### Task 2: Driver recovery ownership

**Files:**
- Modify: `crates/trading-runtime/src/liquidity_driver.rs`
- Modify: `crates/trading-runtime/src/liquidity/engine/tests.rs`

1. Add a failing policy test showing an outstanding gap forces REST recovery even when the latest trade is fresh.
2. Connect every accepted WebSocket ID and REST page to the cursor.
3. Trigger fallback on either stale feed or outstanding gap and request from the cursor's next expected ID.
4. Add rate-limited visible failure/recovery diagnostics.
5. Run runtime unit tests.

### Task 3: Expose recently recovered historical rows

**Files:**
- Modify: `crates/trading-runtime/src/liquidity_engine_snapshot.rs`

1. Add a failing test where an old exchange-time trade has a recent local recovery time.
2. Include rows whose event time is fresh or whose local receipt time is fresh, while preserving causal upper bounds and deterministic ordering.
3. Run snapshot and path-source tests.

### Task 4: Verification and operator binary

**Files:**
- Verify: `scripts/start_ten_minute_path_structure_live.sh`

1. Run formatting and diff checks.
2. Run focused tests, runtime/infra/core tests, and workspace check.
3. Build `trading_system` and `ten_minute_path_structure_raw_oos` in release mode.
4. Do not restart or stop the user's active collector without explicit authority; report the restart command.
