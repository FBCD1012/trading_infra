# Crowd Entry Identity Recovery Implementation Plan

> **For Claude:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task.

**Goal:** Keep Crowd Entry formal-signal, contract, and settlement identities identical and automatically release legacy acknowledged `FormalFrozen` states after restart.

**Architecture:** The liquidity snapshot timestamp is the canonical signal identity. Runtime construction passes that timestamp into the probability lifecycle, while startup reconciliation performs a direct lookup followed by a narrowly scoped exact legacy lookup derived from persisted candidate observation identity.

**Tech Stack:** Rust, Tokio, serde JSON lifecycle state, SQLite settlement kernel, Cargo tests.

---

### Task 1: Lock canonical runtime identity with a failing test

**Files:**
- Modify: `src/crowd_entry/runtime.rs`

**Step 1: Write the failing test**

Extract or introduce a small runtime observation-construction boundary and assert that a snapshot/draft timestamp of `1_000` remains the lifecycle observation time even when local processing time is `1_078`.

**Step 2: Verify RED**

Run: `cargo test --lib crowd_entry::runtime::tests::probability_observation_uses_contract_signal_identity -- --exact`

Expected: FAIL because the current path uses the local Monte Carlo input observation timestamp.

**Step 3: Implement the minimum fix**

Build `ProbabilityRuntimeInputV1.observed_at_ms` and its observation identity from `primary.draft.signal_ts_ms`, while retaining local observation time for data-age calculations and input audit.

**Step 4: Verify GREEN**

Run the focused test again and expect PASS.

### Task 2: Recover legacy acknowledged frozen state

**Files:**
- Modify: `src/crowd_entry/runtime.rs`
- Modify: `src/crowd_entry/settlement.rs` only if a narrow exact lookup helper is required

**Step 1: Write failing tests**

Add a test proving a legacy frozen signal whose candidate observation begins with `1_000` but whose formal timestamp is `1_078` resolves the exact contract identity `1_000 -> 601_000`. Add a negative test for malformed identity.

**Step 2: Verify RED**

Run each new test with `cargo test --lib <full-name> -- --exact` and confirm the intended missing recovery behavior.

**Step 3: Implement the minimum recovery**

Try the current formal timestamp lookup first. If it misses, parse the canonical signal timestamp from the stored observation identity, construct its exact 600-second `ContractId`, and query only that acknowledged result. Feed a match through the existing persisted settlement transition.

**Step 4: Verify GREEN**

Run both focused tests and expect PASS.

### Task 3: Verify runtime behavior and regressions

**Files:**
- Verify all modified Rust and plan files.

**Step 1: Run Crowd Entry library tests**

Run: `cargo test --lib crowd_entry`

Expected: zero failures.

**Step 2: Run standalone process tests**

Run: `cargo test --test crowd_entry_forecast_process`

Expected: zero failures.

**Step 3: Run project verification**

Run: `cargo fmt --check && cargo test --all-targets && git diff --check`

Expected: every command exits zero.

**Step 4: Review behavior boundaries**

Confirm no changes to `config.yaml`, probability thresholds, liquidity execution-grade gates, Monte Carlo parameters, settlement horizon, or Paper/Live flags.
