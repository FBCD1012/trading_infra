# Crowd Entry Concurrent Settlement Implementation Plan

**Goal:** Stop a frozen contract at its fixed ten-minute target, allow later contracts to proceed while older settlements remain pending, and route acknowledgements by exact identity.

**Architecture:** Keep one ordered observation window in `RuntimeState`, hand completed windows to the existing multi-task SQLite settlement kernel, and retain a single physical writer for SQLite/CSV/JSONL. Add an explicit lifecycle handoff transition so an unacknowledged contract no longer owns the discovery controller after its target.

## Task 1: Lifecycle handoff

**Files:** `src/crowd_entry/signal_lifecycle.rs`, `src/crowd_entry/runtime_probability.rs`

- Add failing tests for handoff before target rejection and at-target rearming.
- Add a versioned handoff payload/update that changes `FormalFrozen` to `Idle` without claiming settlement.
- Expose the transition through `ProbabilityRuntimeController` and clear candidate simulation state.

## Task 2: Observation ownership and restart recovery

**Files:** `src/crowd_entry/runtime.rs`

- Replace lag-based active-window expiry tests with target-based handoff tests.
- Restore only future pending payloads into path observation; keep all due payloads in SQLite.
- On startup, hand off a restored frozen lifecycle whose target is already due.
- Before any new Monte Carlo input is built, hand off the current window when local or market time reaches its target.

## Task 3: Exact settlement routing

**Files:** `src/crowd_entry/runtime.rs`

- Add a failing test where an old result arrives while a different signal is frozen.
- Parse and validate each result before lifecycle mutation.
- Settle the controller only for the matching frozen signal; otherwise append an idempotent terminal event for the old signal while preserving current runtime state.

## Task 4: Verification

- Run focused Crowd Entry lifecycle/runtime/settlement tests.
- Run `cargo test` for the repository.
- Run `cargo build --release` and inspect the final diff/status.

