# Crowd Entry Readiness And Restart Recovery Implementation Plan

> **For Claude:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task.

**Goal:** Calculate Crowd Entry research probabilities with a fresh real order book despite quiet aggTrade timing, and keep paired conflict review alive after restart.

**Architecture:** Replace the composite execution-grade early return with a narrow Crowd Entry readiness policy whose inputs expose order-book and depth freshness explicitly. Add a one-observation rehydration state to the probability controller so restored lifecycles regain the non-persisted paired-review snapshot before conflict detection resumes.

**Tech Stack:** Rust, serde lifecycle state, Cargo tests.

---

### Task 1: Reproduce the readiness veto

**Files:**
- Modify: `src/crowd_entry/runtime.rs`

1. Add a failing unit test proving a fresh Ready order book is accepted even
   when the service composite execution grade is false because aggTrade is old.
2. Add rejection assertions for stale depth, stale order book, missing summary,
   and stale API snapshot.
3. Run the exact test and confirm RED.

### Task 2: Implement Crowd Entry-specific readiness

**Files:**
- Modify: `src/crowd_entry/runtime.rs`
- Modify: `src/crowd_entry/display.rs`

1. Implement the smallest readiness value object and policy matching the design.
2. Use it in `RuntimeState::process_snapshot` instead of
   `snapshot.snapshot.is_execution_grade`.
3. Keep real-trade Monte Carlo blockers unchanged.
4. Update the focused display expectation if necessary.
5. Run Crowd Entry runtime and display tests and confirm GREEN.

### Task 3: Reproduce restart conflict failure

**Files:**
- Modify: `src/crowd_entry/runtime_probability.rs`

1. Add a failing test that restores a Candidate, sends material opposite
   evidence immediately, and requires a no-op rehydration rather than an error.
2. Send a second opposite observation and require normal paired review.
3. Run the exact test and confirm RED.

### Task 4: Implement snapshot rehydration

**Files:**
- Modify: `src/crowd_entry/runtime_probability.rs`

1. Track whether the in-memory paired snapshot needs rehydration.
2. Consume the first ready input only to rebuild the snapshot.
3. Resume unchanged conflict logic from the next input.
4. Run probability runtime tests and confirm GREEN.

### Task 5: Verify and commit main

1. Run `cargo fmt --check && git diff --check`.
2. Run `cargo test`.
3. Run `cargo build --release`.
4. Commit only source/tests/design documents; preserve runtime artifacts.
