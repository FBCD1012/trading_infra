# Crowd Path Monte Carlo Implementation Plan

> **For Claude:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task.

**Goal:** Add path-dependent Monte Carlo probabilities for entry-zone touch, follow-through, absorption reversal, liquidity-sweep reversal, and unexplained opposite settlement while preserving the isolated fixed-ten-minute Crowd Entry lifecycle.

**Architecture:** A new pure path_monte_carlo module owns geometry, per-path state, mutually exclusive outcomes, probability invariants, and research advice. The existing Monte Carlo loop feeds each simulated price/flow step into that state and freezes one nested path estimate. New probability and settlement CSVs remain separate from existing Crowd Entry and Alpha/Paper outputs.

**Tech Stack:** Rust, serde, deterministic Monte Carlo simulation, existing settlement evidence, append-only CSV, Cargo tests.

---

### Task 1: Path domain and probability invariants

**Files:**
- Create: src/crowd_entry/path_monte_carlo.rs
- Modify: src/crowd_entry/mod.rs

**Steps:**

1. Write failing LONG/SHORT classification tests for Follow, AbsorbReverse, SweepReverse, DirectOpposite and Unresolved.
2. Run cargo test --lib crowd_entry::path_monte_carlo::tests and verify RED.
3. Implement CrowdPathOutcome, CrowdPathEstimateV1, count aggregation and sum-to-one validation.
4. Run focused tests and verify GREEN.
5. Commit.

The estimate contains unconditional touch/activation/outcome probabilities, conditional mechanism probabilities and reclaim-given-sweep.

### Task 2: Entry and adverse-liquidity geometry

**Files:**
- Modify: src/crowd_entry/path_monte_carlo.rs
- Modify: src/crowd_entry/runtime.rs

**Steps:**

1. Write failing tests proving LONG selects the nearest lower structural zone, SHORT the nearest upper zone, and both use deterministic one-width fallback.
2. Verify RED.
3. Implement CrowdPathContextV1 with primary_direction, entry_zone and adverse_liquidity_zone.
4. Build it from the frozen primary candidate and all planned zones before registration filtering.
5. Verify GREEN and commit.

### Task 3: Per-path state tracking

**Files:**
- Modify: src/crowd_entry/path_monte_carlo.rs
- Modify: src/crowd_entry/monte_carlo.rs
- Modify: src/crowd_entry/runtime.rs

**Steps:**

1. Write failing tests showing same-side impact raises follow probability, absorption plus weak response raises absorb reverse, a closer adverse zone raises sweep probability, and identical inputs are deterministic.
2. Verify RED.
3. For every simulated step, compute path price, detect zone crossing, accumulate post-touch flow, freeze first matching 5% activation, detect adverse crossing/reclaim, and track favorable excursion.
4. Classify once at the fixed terminal boundary.
5. Add an optional serde-defaulted CrowdPathEstimateV1 to the frozen MonteCarloEstimateV1.
6. Verify new and existing Monte Carlo tests, then commit.

### Task 4: Advice and terminal display

**Files:**
- Modify: src/crowd_entry/path_monte_carlo.rs
- Modify: src/crowd_entry/display.rs

**Steps:**

1. Write failing advice/display tests for zone touch, activation, follow, absorb reverse, sweep reverse, unknown opposite and conditional probability.
2. Verify RED.
3. Implement FOLLOW, ABSORB_REVERSE, SWEEP_REVERSE, OPPOSITE and OBSERVE selection using the existing research threshold.
4. Require sufficient unconditional activation before mechanism advice.
5. Replace the old registration layout with one quiet freeze card that explicitly separates unconditional probabilities from probabilities conditional on activation.
6. Add deduplicated one-line events for entry-zone touch, primary-direction activation, adverse-zone touch and entry-zone reclaim. Do not redraw the full card on polling updates.
7. Edge-trigger liquidity, OI and NOT_READY operational messages so unchanged technical state stays silent.
8. Verify GREEN and commit.

### Task 5: Isolated path probability recorder

**Files:**
- Create: src/crowd_entry/path_monte_carlo_recorder.rs
- Modify: src/crowd_entry/mod.rs
- Modify: src/crowd_entry/recorder.rs
- Modify: src/crowd_entry/runtime.rs

**Steps:**

1. Write failing tests for crowd_path_probabilities_v1.csv, stable header, contract-id idempotency, and unchanged old Monte Carlo files.
2. Verify RED.
3. Implement append-only recorder with legacy-header rotation.
4. Append exactly once when a ready contract freezes.
5. Verify all recorder tests and commit.

### Task 6: Fixed-ten-minute path settlement

**Files:**
- Modify: src/crowd_entry/settlement.rs
- Modify: src/crowd_entry/recorder.rs
- Modify: src/crowd_entry/runtime.rs
- Modify: src/crowd_entry/display.rs

**Steps:**

1. Write failing tests for entry touch, adverse-zone touch for both directions, reclaim by settlement, same/opposite terminal direction, old payload compatibility, and settlement idempotency.
2. Verify RED.
3. Add crowd_path_settlements_v1.csv driven by the existing acknowledged settlement result.
4. Record only observable facts; do not label direct opposite as proven institutional absorption.
5. Print one final settlement card containing fixed-window result, actual zone/adverse-zone/reclaim facts, frozen mechanism probabilities and prediction/result agreement.
6. Verify settlement/display/restart tests and commit.

### Task 7: Isolation and lifecycle integration

**Files:**
- Modify: src/crowd_entry/contract.rs
- Modify: src/crowd_entry/runtime.rs
- Modify: tests/crowd_entry_forecast_process.rs

**Steps:**

1. Add failing assertions that NOT_READY does not register, READY builds the path simulation once, later changes only record paths, and each window produces one path probability and one settlement.
2. Verify RED.
3. Wire context into the existing frozen simulation call without adding a feed, process, command or settlement lane.
4. Verify Crowd Entry process isolation and first-SIGINT exit.
5. Commit.

### Task 8: Full verification and integration

**Steps:**

1. Run cargo fmt --check.
2. Run cargo test --lib crowd_entry.
3. Run cargo test --test crowd_entry_forecast_process.
4. Run cargo test --quiet.
5. Run cargo build --release.
6. Review output isolation and probability invariants.
7. Commit verified changes and integrate only after explicit direction. Do not push or restart running services without separate authorization.
