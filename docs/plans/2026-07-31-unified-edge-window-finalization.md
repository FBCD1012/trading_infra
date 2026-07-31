# Unified Edge Window Finalization Implementation Plan

> **For Claude:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task.

**Goal:** Remove startup-driven Alpha Edge generation and finalize Alpha reports only from the settled two-hour research window queue.

**Architecture:** The existing microstructure watcher remains the single window state engine and report queue. The Alpha CLI gains an exact half-open time filter plus window provenance, while the watcher invokes it only from a due report job and suppresses empty Edge artifacts.

**Tech Stack:** Bash orchestration, Rust, Clap, Chrono, Serde, Cargo tests.

---

### Task 1: Lock launcher ownership with a failing test

**Files:**
- Modify: `tests/start_services_script.rs`
- Modify: `scripts/start_all_strategy_research.sh`

**Step 1: Write the failing test**

Change the all-strategy launcher assertion so it requires:

```rust
assert!(!script.contains("test_alpha_strategies.sh"));
assert!(!script.contains("ALPHA_WATCH_PID"));
assert!(script.contains("GENERATION_ID=\"$SESSION_ID\""));
```

**Step 2: Run test to verify it fails**

Run:

```bash
cargo test --test start_services_script all_strategy_research_launcher_runs_orderbook_alpha_and_forward_edge_watchers -- --exact
```

Expected: FAIL because the launcher still starts the independent Alpha watcher.

**Step 3: Write minimal implementation**

Remove the Alpha watcher process, its cleanup branches, and its liveness branch. Pass the Alpha
settings, markout path, generation ID, and session-scoped queue location into
`watch_microstructure_edge.sh`.

**Step 4: Run test to verify it passes**

Run the same focused test. Expected: PASS.

### Task 2: Add exact Alpha window filtering

**Files:**
- Modify: `src/research/alpha_context.rs`

**Step 1: Write the failing test**

Add a unit test with samples immediately before, at the start, immediately before the end, and at
the end. Assert that only `[start, end)` remains.

**Step 2: Run test to verify it fails**

Run:

```bash
cargo test research::alpha_context::tests::filters_alpha_context_records_to_half_open_window -- --exact
```

Expected: FAIL because the filter does not exist.

**Step 3: Write minimal implementation**

Add:

```rust
pub fn filter_alpha_context_records_by_window(
    records: &[AlphaContextMarkoutRecord],
    window_start_ms: i64,
    window_end_ms: i64,
) -> anyhow::Result<Vec<AlphaContextMarkoutRecord>>
```

Reject invalid bounds and retain only parseable sample times where
`window_start_ms <= timestamp < window_end_ms`.

**Step 4: Run test to verify it passes**

Run the same focused test. Expected: PASS.

### Task 3: Add Alpha report window provenance and empty-output semantics

**Files:**
- Modify: `src/main/cli.rs`
- Modify: `src/main/dispatch.rs`
- Modify: `src/main/tests.rs`
- Modify: `src/research/alpha_context.rs`

**Step 1: Write failing CLI and dispatch-facing tests**

Require `alpha-context-edge` to accept window bounds, generation ID, finalized time, and
`--skip-empty-output`. Add a report serialization assertion for the window metadata.

**Step 2: Run tests to verify they fail**

Run:

```bash
cargo test main::tests::alpha_context_edge_accepts_exact_window_finalization -- --exact
cargo test research::alpha_context::tests::serializes_window_provenance -- --exact
```

Expected: FAIL because the arguments and metadata are missing.

**Step 3: Write minimal implementation**

Add the CLI fields. Validate paired bounds, filter before analysis, attach an
`AlphaContextWindowFinalization` object to the report, and return successfully without writing
`output_json` when `--skip-empty-output` is set and `groups` is empty.

**Step 4: Run focused tests**

Run the two focused tests. Expected: PASS.

### Task 4: Finalize Alpha from the shared report job

**Files:**
- Modify: `tests/start_services_script.rs`
- Modify: `scripts/watch_microstructure_edge.sh`

**Step 1: Write the failing watcher test**

Require `run_report_job()` to call an Alpha report function with:

```text
--window-start-ms
--window-end-ms
--generation-id
--finalized-at-ms
--skip-empty-output
```

Assert that the Alpha command does not occur in the scheduler loop before job finalization.

**Step 2: Run test to verify it fails**

Run:

```bash
cargo test --test start_services_script microstructure_edge_watcher_finalizes_alpha_from_the_settled_window_job -- --exact
```

Expected: FAIL because the shared worker does not run Alpha.

**Step 3: Write minimal implementation**

Add an Alpha report function that writes to a staged path, treats a missing staged file as
“no Edge”, atomically installs and compresses a non-empty report, and returns real execution or
storage errors. Call it from `run_report_job()`.

**Step 4: Run focused tests**

Run the watcher test and Bash syntax checks. Expected: PASS.

### Task 5: Regression verification

**Files:**
- Verify only

**Step 1: Run focused suites**

```bash
cargo test research::alpha_context
cargo test main::tests::alpha_context_edge
cargo test --test start_services_script
bash -n scripts/start_all_strategy_research.sh scripts/watch_microstructure_edge.sh scripts/test_alpha_strategies.sh
```

Expected: all PASS.

**Step 2: Run repository verification**

```bash
cargo fmt --check
cargo test
```

Expected: all PASS with only already-declared ignored long research tests.
