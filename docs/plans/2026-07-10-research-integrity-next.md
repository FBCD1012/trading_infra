# Research Integrity Next Implementation Plan

> **For Claude:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task.

**Goal:** Prevent legacy microstructure rows from contaminating context conclusions, add time-ordered out-of-sample validation, and remove gzip/budget work from the order-book hot path.

**Architecture:** Keep legacy rows readable for historical baselines, but make context-conditioned reports require complete v2 metadata. Split research selection from chronological evaluation with an explicit holdout report. Make hot-path writers rotate by atomic rename only and send compression/budget pruning to a bounded background maintenance worker.

**Tech Stack:** Rust, Tokio, CSV/JSONL artifacts, shell monitoring script, existing `cargo test` suite.

---

### Task 1: Separate legacy and v2 schemas

**Files:**
- Modify: `src/research/microstructure_edge.rs`
- Test: `tests/microstructure_research.rs`

**Steps:**
1. Write a failing test proving legacy rows remain loadable but are labeled `legacy` and excluded from context-conditioned groups.
2. Run the focused test and confirm the expected failure.
3. Add schema classification based on required v2 columns and make `Unknown` context rows available only to an explicit legacy baseline path.
4. Add report counters for `legacy_rows`, `v2_rows`, and `excluded_incomplete_context_rows`.
5. Run focused research tests.

### Task 2: Add chronological out-of-sample validation

**Files:**
- Modify: `src/research/microstructure_edge.rs`, `src/main.rs`
- Test: `tests/microstructure_research.rs`

**Steps:**
1. Write a failing test proving an earlier discovery segment cannot contribute to the evaluation segment’s condition selection.
2. Run the test and confirm the expected failure.
3. Add a chronological split API with configurable train fraction and minimum train/evaluation event clusters.
4. Report train EV, evaluation EV, evaluation Edge, evaluation CI, and evaluation positive-window ratio.
5. Add CLI options and JSON output fields without changing live Alpha or paper registration.
6. Run focused research and CLI parsing tests.

### Task 3: Move compression and budget maintenance off the hot path

**Files:**
- Modify: `src/storage.rs`, `src/liquidity/engine/mod.rs`, `src/liquidity/microstructure.rs`
- Test: `tests/microstructure_upgrade.rs`

**Steps:**
1. Write a failing test proving the hot-path append only renames/queues maintenance and does not synchronously gzip.
2. Run the test and confirm the expected failure.
3. Add a bounded Tokio maintenance worker with a deduplicated path queue and explicit error reporting.
4. Change depth writers to enqueue rotation/pruning work after append while retaining active-file safety.
5. Add shutdown draining and SLO/error reporting for maintenance failures.
6. Run focused storage/liquidity tests, then the full suite.

### Task 4: Verify and report runtime state

**Files:**
- Modify: `scripts/watch_microstructure_edge.sh` only if required by tests.
- Test: `tests/start_services_script.rs`

**Steps:**
1. Add stale-state/heartbeat coverage for the two-hour watcher.
2. Run shell syntax and focused script tests.
3. Run `cargo fmt --check && cargo test && git diff --check`.
4. Inspect active logs, schema counters, and compressed storage state without deleting user data.

