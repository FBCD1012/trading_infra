# Crowd Entry Volatility Gate Implementation Plan

> **For Claude:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task.

**Goal:** Prevent Crowd Entry from publishing false high-confidence probabilities when real multi-window volatility is unavailable, and remove the unvalidated one-minute momentum carry.

**Architecture:** The liquidity layer owns realized-volatility calculation and coverage validation. The Crowd Entry input/Monte Carlo layer rejects missing volatility instead of substituting trade-tick residuals; the structural cold-start model uses no fixed directional drift.

**Tech Stack:** Rust, serde, cargo test, Tokio runtime.

---

### Task 1: Enforce volatility coverage in liquidity

**Files:**
- Modify: `src/liquidity/monitor.rs`

1. Add a failing test with only 60 seconds of trades and assert that 180/600-second volatility is absent.
2. Run the focused test and confirm it fails because all three windows are currently populated.
3. Require at least the configured fraction of elapsed-window coverage before returning volatility.
4. Run the monitor tests and confirm they pass.

### Task 2: Block Monte Carlo without real volatility

**Files:**
- Modify: `src/crowd_entry/monte_carlo.rs`
- Modify: `src/crowd_entry/monte_carlo_input.rs`

1. Add a failing test that removes all realized-volatility fields from an otherwise valid input and expects `NOT_READY` with a volatility blocker.
2. Run the focused test and confirm it fails because residual fallback currently returns `READY`.
3. Add a blocker during input construction and remove residual-volatility horizon fallback.
4. Run Crowd Entry Monte Carlo tests and confirm they pass.

### Task 3: Remove unvalidated momentum carry

**Files:**
- Modify: `src/crowd_entry/monte_carlo.rs`

1. Add a failing test asserting cold-start `recent_price_drift_bps_per_sec == 0` even when the previous minute moved.
2. Run the focused test and confirm the hard-coded carry makes it fail.
3. Set cold-start directional drift to zero while preserving the raw feature in the frozen parameter snapshot for later fitting.
4. Run the focused test and Monte Carlo suite.

### Task 4: Verify runtime compatibility

**Files:**
- Test: `tests/crowd_entry_forecast_process.rs`
- Test: `tests/crowd_entry_calibration.rs`
- Test: `tests/crowd_entry_failure_patterns.rs`

1. Run focused integration tests.
2. Run `cargo fmt --check` and `cargo test`.
3. Build `cargo build --release`.
4. Restart the liquidity service and verify `/v1/liquidity/snapshot` includes realized-volatility fields before starting Crowd Entry.
