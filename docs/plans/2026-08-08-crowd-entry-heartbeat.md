# Crowd Entry Monte Carlo Heartbeat Implementation Plan

> **For Claude:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task.

**Goal:** Replace noisy Crowd Entry observation output with a 30-second Monte Carlo probability heartbeat while preserving formal freeze, settlement, and error output.

**Architecture:** Keep probability computation and lifecycle unchanged. Add focused heartbeat formatting in `crowd_entry::display`, reuse the existing runtime evaluation gate for throttling, and suppress warmup/path progress printing from the runtime display boundary.

**Tech Stack:** Rust 2024, Tokio runtime, existing Crowd Entry lifecycle and display modules, Cargo tests.

---

### Task 1: Define the heartbeat display contract

**Files:**
- Modify: `src/crowd_entry/display.rs`
- Test: `src/crowd_entry/display.rs`

1. Add failing tests for ready, frozen, and not-ready heartbeat lines.
2. Run `cargo test crowd_entry::display --lib` and confirm the new tests fail.
3. Add a small heartbeat display data type and formatter.
4. Run the focused display tests and confirm they pass.

### Task 2: Replace noisy runtime output

**Files:**
- Modify: `src/crowd_entry/runtime.rs`
- Test: `src/crowd_entry/runtime.rs`

1. Add failing tests for the 30-second heartbeat gate and output-state selection.
2. Replace pending research conclusion printing with heartbeat printing.
3. Route not-ready observations through the same heartbeat gate.
4. Stop printing warmup progress and path observation events while preserving their internal state updates.
5. Keep registered freeze and acknowledged settlement cards unchanged.
6. Run focused Crowd Entry runtime tests.

### Task 3: Verify and build

**Files:**
- Verify only.

1. Run `cargo fmt --all -- --check`.
2. Run `cargo test --lib` and confirm all tests pass.
3. Run `cargo build --release`.
4. Commit the implementation directly on `main`.
