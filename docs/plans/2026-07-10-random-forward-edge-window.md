# Random Forward Edge Window Implementation Plan

> **For Claude:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task.

**Goal:** Build reproducible realtime random-start two-hour Edge research windows with ten-minute markout finalization.

**Architecture:** Keep realtime collection in the existing liquidity service and make the watch script a forward-window scheduler. Add an explicit timestamp-range report API in the research module so each finalized artifact contains only its predeclared window and carries schedule metadata.

**Tech Stack:** Rust, clap, serde, chrono, Bash, Cargo tests

---

### Task 1: Define Explicit Forward Window Reporting

**Files:**
- Modify: `tests/microstructure_research.rs`
- Modify: `src/research/microstructure_edge.rs`

**Step 1:** Add a failing test that expects start-inclusive/end-exclusive filtering and serialized schedule metadata.

**Step 2:** Run `cargo test --test microstructure_research forward_window` and confirm it fails because the API is missing.

**Step 3:** Add `ForwardWindowMetadata`, `ForwardWindowEdgeReport`, strict range filtering, and report construction.

**Step 4:** Re-run the focused test and confirm it passes.

### Task 2: Expose Forward Window CLI Arguments

**Files:**
- Modify: `src/main.rs`

**Step 1:** Extend the existing CLI parsing test with explicit window and schedule metadata arguments and confirm compilation fails.

**Step 2:** Add the arguments and select the forward-window report path when strict boundaries are present. Reject incomplete or invalid boundary pairs.

**Step 3:** Run the focused main binary tests and confirm they pass.

### Task 3: Replace Historical Watch Loop With Forward Scheduler

**Files:**
- Modify: `tests/start_services_script.rs`
- Modify: `scripts/watch_microstructure_edge.sh`

**Step 1:** Change the script contract test to require four-hour slots, 0-120 minute deterministic offsets, two-hour windows, 600-second settlement delay, persisted state, strict CLI boundaries, heartbeats, and gzip output. Confirm the old script fails.

**Step 2:** Implement the persisted forward scheduler, collector health gate, phase heartbeats, missed-window advancement, strict report invocation, and compressed output.

**Step 3:** Run the focused script test and a `bash -n` syntax check.

### Task 4: Verify The Complete Change

**Files:**
- Review all modified source, test, script, and plan files.

**Step 1:** Run `cargo fmt --check`.

**Step 2:** Run `cargo test` and confirm all suites pass.

**Step 3:** Inspect `git diff --check` and the final scoped diff.
