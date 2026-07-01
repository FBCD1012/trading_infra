# Stable Crowding Display Implementation Plan

> **For Claude:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task.

**Goal:** Replace noisy multi-line retail crowding and liquidation-map event output with a persistence-confirmed, shock-invalidating single-line observation.

**Architecture:** Add a display-only crowding state machine owned by `app/*`. It consumes realtime observation snapshots and prices, confirms candidates by duration and score lead, and emits compact state transitions. The underlying observation plugin and Alpha decision pipeline remain unchanged.

**Tech Stack:** Rust, chrono, existing app runtime and observation contracts.

---

### Task 1: Specify stable observation behavior

**Files:**
- Test: `src/app/tests.rs`
- Modify: `src/app/retail_crowding.rs`

1. Add failing tests for 20-second persistence, score-lead rejection, quiet score updates, stable direction reversal, $50 bucket movement, and 35-bps shock invalidation.
2. Run `cargo test --lib stable_retail_crowding` and verify the tests fail for missing state-machine behavior.
3. Implement the minimal state machine and event enum.
4. Run the focused tests and verify they pass.

### Task 2: Compact combined display

**Files:**
- Test: `src/app/tests.rs`
- Modify: `src/app/display.rs`

1. Add a failing test for the single-line stable and shock formats.
2. Run the focused display test and verify failure against the current three-line output.
3. Implement one-line formatting with local timestamp, score comparison, directional entry zone, liquidation zone, and stable duration.
4. Run the focused display tests.

### Task 3: Runtime wiring and duplicate removal

**Files:**
- Modify: `src/app.rs`
- Modify: `src/app/bootstrap.rs`
- Modify: `src/app/runtime.rs`
- Test: `src/app/tests.rs`

1. Replace independent map/crowding notices with one state-machine event.
2. Feed every realtime price and crowding snapshot into the state machine.
3. Remove the separate map line from heartbeat and append only one compact crowding status when stable.
4. Confirm Telegram, Alpha assessment, paper registration, and execution paths are untouched.

### Task 4: Verification

1. Run `cargo fmt --check`.
2. Run `git diff --check`.
3. Run focused app tests.
4. Run `cargo test -q`.
5. Confirm the diff changes display/runtime observation code only.
