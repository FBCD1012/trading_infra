# Crowd Entry Settlement Rearm Implementation Plan

> **For Claude:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task.

**Goal:** Make `crowd-entry-forecast` leave `FormalFrozen` after an acknowledged settlement and release later independent signals, including after a crash/restart gap.

**Architecture:** The signal lifecycle owns the terminal transition, the probability controller exposes it to runtime orchestration, and the Crowd Entry settlement runtime provides a narrow acknowledged-result lookup for startup reconciliation. SQLite remains authoritative for settlement acknowledgement; lifecycle JSON and journals remain the audit mirror.

**Tech Stack:** Rust, Tokio, rusqlite-backed settlement kernel, serde JSON journals, Cargo tests.

---

### Task 1: Define lifecycle terminal and rearm behavior

**Files:**
- Modify: `src/crowd_entry/signal_lifecycle.rs`

**Step 1: Write the failing test**

Add a test that releases a formal signal, calls the wished-for `settle("settlement-1")`, verifies `LifecycleUpdate::Settled` retains the signal and settlement IDs, then submits a later decisive observation and expects a new `FormalReleased` signal.

**Step 2: Run test to verify it fails**

Run: `cargo test --release crowd_entry::signal_lifecycle::tests::settled_signal_rearms_on_the_next_observation -- --exact`

Expected: compilation fails because `SignalLifecycleEngine::settle` does not exist.

**Step 3: Write minimal implementation**

Add `SignalLifecycleEngine::settle(&mut self, settlement_id: impl Into<String>)`. Validate a non-empty ID, require `FormalFrozen`, create `SettledSignalV1`, persist it in the engine state, and return `LifecycleUpdate::Settled`. Route observations in `LifecycleStateV1::Settled` through `observe_idle`.

**Step 4: Run test to verify it passes**

Run the same focused test and expect PASS.

### Task 2: Expose settlement through the probability controller

**Files:**
- Modify: `src/crowd_entry/runtime_probability.rs`

**Step 1: Write the failing test**

Add a controller test that produces a formal signal, calls `settle`, verifies the settled update, and confirms a later qualifying controller observation can produce a new formal signal.

**Step 2: Run test to verify it fails**

Run: `cargo test --release crowd_entry::runtime_probability::tests::settlement_rearms_probability_runtime -- --exact`

Expected: compilation fails because `ProbabilityRuntimeController::settle` does not exist.

**Step 3: Write minimal implementation**

Delegate to the lifecycle engine and pass the resulting update through `remember_candidate_snapshot` so frozen candidate simulation context is cleared.

**Step 4: Run test to verify it passes**

Run the focused test and expect PASS.

### Task 3: Wire acknowledgement and restart reconciliation

**Files:**
- Modify: `src/crowd_entry/contract.rs`
- Modify: `src/crowd_entry/settlement.rs`
- Modify: `src/crowd_entry/runtime.rs`

**Step 1: Write failing tests**

Add a settlement-runtime test proving an acknowledged result can be looked up by Crowd Entry contract ID. Add a runtime test for a helper that settles and persists a frozen probability lifecycle from an acknowledged result.

**Step 2: Run tests to verify they fail**

Run the new tests individually with `cargo test --release <full-test-name> -- --exact` and expect missing-API failures.

**Step 3: Write minimal implementation**

Make `ContractId::new` crate-visible. Add a narrow `acknowledged_result` lookup to `CrowdEntryMonteCarloSettlementRuntime`. On newly acknowledged dispatch results, settle and persist the probability lifecycle before releasing the active contract. During startup, if restored state is `FormalFrozen`, derive its contract ID, query SQLite, and apply the same transition when the result is already acknowledged.

**Step 4: Run focused tests**

Run the new tests and the existing Crowd Entry process/restart tests; expect PASS.

### Task 4: Verify the branch

**Files:**
- Verify all modified Rust and documentation files.

**Step 1: Format**

Run: `cargo fmt --check`

Expected: exit 0.

**Step 2: Focused suite**

Run: `cargo test --release crowd_entry -- --nocapture`

Expected: all Crowd Entry unit tests pass.

**Step 3: Process suite**

Run: `cargo test --release --test crowd_entry_forecast_process -- --nocapture`

Expected: all standalone process tests pass.

**Step 4: Full suite**

Run: `cargo test --release`

Expected: exit 0 with no failed tests.

**Step 5: Review**

Run `git diff --check`, inspect `git diff`, and confirm no strategy threshold, Monte Carlo, 600-second horizon, price protocol, or Paper/Live behavior changed.

