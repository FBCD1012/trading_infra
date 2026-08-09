# Liquidity Volatility Stability Implementation Plan

> **For Claude:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task.

**Goal:** Replace count-bounded volatility calculation with an in-memory time-bucket tracker that reliably reports 60/180/600-second realized volatility and explicit readiness reasons.

**Architecture:** A dedicated tracker in the liquidity layer owns fifteen minutes of five-second close buckets and produces value plus quality metadata for each requested window. The engine updates it on every valid `aggTrade`; snapshots and health responses consume its immutable calculation results without persistence or synthetic fallback.

**Tech Stack:** Rust, chrono, serde, Tokio, existing liquidity engine and Axum service contracts.

---

### Task 1: Time-bucket volatility tracker

**Files:**
- Create: `src/liquidity/volatility.rs`
- Modify: `src/liquidity/mod.rs`

**Steps:**
1. Write failing unit tests for same-bucket replacement, fifteen-minute time retention, independent window readiness, internal-gap rejection, stale-latest rejection, and warm-up remaining seconds.
2. Run `cargo test --lib liquidity::volatility::tests -- --nocapture` and confirm failures are caused by the missing tracker.
3. Implement the smallest `RealizedVolatilityTracker`, `VolatilityWindowSnapshot`, and readiness-reason types needed by the tests.
4. Re-run the focused tests and confirm they pass.

### Task 2: Engine ingestion and snapshot integration

**Files:**
- Modify: `src/liquidity/engine/state.rs`
- Modify: `src/liquidity/engine/mod.rs`
- Modify: `src/liquidity/engine/bootstrap.rs`
- Modify: `src/liquidity/engine/snapshot.rs`
- Modify: `src/liquidity/monitor.rs`
- Modify: `src/liquidity/domain/types.rs`

**Steps:**
1. Add failing monitor/engine tests proving volatility remains available when a count-bounded raw buffer would have discarded the time window, and proving short windows become ready before long windows.
2. Run the focused liquidity tests and confirm the expected failures.
3. Add the tracker to engine state, update it for WebSocket and REST fallback samples, and pass its snapshots into monitor construction.
4. Remove the old per-snapshot raw-trade volatility scan while keeping trade-flow quantities unchanged.
5. Re-run focused engine and monitor tests.

### Task 3: Explain readiness through the service API

**Files:**
- Modify: `src/liquidity/service/api.rs`
- Modify: `src/liquidity/service/mod.rs`
- Modify: `src/liquidity/engine/tests.rs`

**Steps:**
1. Write failing tests for health responses containing overall volatility readiness and 60/180/600-second status metadata.
2. Run the focused service tests and confirm they fail because the fields do not exist.
3. Populate the health contract from the latest volatility snapshots with value, coverage, max gap, remaining warm-up, and reason.
4. Re-run focused service tests and compatibility serialization tests.

### Task 4: Regression verification and runtime validation

**Files:**
- Modify only if a regression test exposes a defect.

**Steps:**
1. Run `cargo fmt --check`.
2. Run all focused liquidity and Crowd Entry tests.
3. Run `cargo test --quiet`.
4. Run `cargo build --release`.
5. Restart the supervised main-branch runtime once and verify health reports 60/180/600-second warm-up progression without false volatility values.
6. Verify 60 and 180-second values become ready independently and the 600-second value remains explicitly `warming_up` until its real coverage threshold is reached.
