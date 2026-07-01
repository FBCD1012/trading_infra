# Stable Liquidation Map Implementation Plan

> **For Claude:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task.

**Goal:** Turn the raw estimated liquidation projections into stable, fixed-price zones suitable for realtime observation without changing Alpha decisions.

**Architecture:** The pure estimator emits raw exposure into fixed absolute price buckets. A separate pure stabilizer aligns equal bucket IDs across snapshots and applies a time-based EMA. Runtime keeps incumbent dominant zones with challenger hysteresis; display uses the stable zones and shows an observed amount range while structured snapshots retain raw bands.

**Tech Stack:** Rust, serde, chrono, existing realtime liquidity event stream.

---

### Task 1: Fixed absolute buckets

**Files:**
- Modify: `src/liquidation_map.rs`
- Modify: `src/app/liquidation_map.rs`
- Test: `tests/liquidation_map.rs`

1. Write a failing test proving the same projected price remains in the same `$50` bucket when current price changes.
2. Add `band_size_usdt` to estimator input/output while preserving effective bps diagnostics.
3. Aggregate by `floor(liquidation_price / band_size_usdt)`.
4. Run focused tests.

### Task 2: Time-based EMA stabilizer

**Files:**
- Modify: `src/liquidation_map.rs`
- Test: `tests/liquidation_map.rs`

1. Write failing tests for equal-bucket EMA, missing-band decay, and first-snapshot passthrough.
2. Add `stabilize_liquidation_map(previous, raw, elapsed_ms, tau_ms)`.
3. Recompute totals and relative strengths after smoothing.
4. Keep model metadata explicit: raw versus stabilized.

### Task 3: Dominant-zone hysteresis

**Files:**
- Modify: `src/app/liquidation_map.rs`
- Modify: `src/app.rs`
- Modify: `src/app/bootstrap.rs`
- Test: `src/app/tests.rs`

1. Write failing tests showing a challenger cannot replace an incumbent until it leads by 15% continuously for 10 seconds.
2. Track incumbent and challenger state separately for long-below and short-above zones.
3. Attach selected stable zones to the runtime map without altering raw estimates.

### Task 4: Stable display and range

**Files:**
- Modify: `src/liquidation_map.rs`
- Modify: `src/app/display.rs`
- Test: `src/app/tests.rs`

1. Write a failing display test requiring `稳定` plus an amount range.
2. Display incumbent zones, with range derived from raw and EMA values.
3. Keep raw full bands in JSON/paper records.

### Task 5: Verification

1. Run `cargo fmt` and `cargo fmt --check`.
2. Run `cargo test --test liquidation_map`.
3. Run focused app tests.
4. Run `cargo test -q`.
5. Confirm Alpha matching and execution logic are unchanged.
