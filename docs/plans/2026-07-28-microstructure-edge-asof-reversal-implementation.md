# Microstructure Edge / As-Of Reversal Split Implementation Plan

> **For Claude:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task.

**Goal:** Add a strict as-of reversal research report beside the existing realized Edge report without changing Live Alpha or paper behavior.

**Architecture:** Add reusable as-of reversal types and calculations to `src/research/microstructure_edge.rs`, expose a dedicated CLI command in the existing command/dispatch layers, and extend `scripts/watch_microstructure_edge.sh` to write both compressed artifacts. Preserve the existing `microstructure-edge` command as the realized outcome report and add explicit timing metadata.

**Tech Stack:** Rust, Clap, serde, CSV parser already used by the project, shell watcher, `cargo test`.

---

### Task 1: Lock the as-of semantics with failing tests

**Files:**
- Modify: `tests/microstructure_research.rs`
- Modify: `tests/main_cli.rs` or the existing main CLI test module discovered by `rg`

**Step 1: Write failing tests**

Add focused tests for a new as-of report API using rows with known sample/settlement times:

- a future row in the same UTC hour must not change the earlier candidate's prior-only baseline;
- `Up + ReverseCvd` reports `Down` as the implied side;
- an unsettled 600-second row is excluded from the 600-second report;
- the report exposes signal time and availability/finalization time separately.

**Step 2: Run the focused tests**

Run: `cargo test --test microstructure_research asof_reversal -- --exact`

Expected: FAIL because the new report types/functions do not exist.

### Task 2: Add the as-of reversal research model

**Files:**
- Modify: `src/research/microstructure_edge.rs`
- Modify: `src/research/mod.rs` only if a new submodule is required

**Step 1: Implement the smallest API**

Add serializable types for report metadata, horizon metrics, and grouped reversal metrics. Reuse existing eligibility, clustering, direction mapping, markout parsing, and block bootstrap helpers.

Implement a builder that:

- sorts by `sample_time`;
- clusters observations using the existing 15-second rule;
- evaluates only settled `30/60/180/600` horizons;
- constructs each candidate baseline from rows with completed `actual_markout_time <= candidate.sample_time`;
- returns an explicit unavailable-baseline state when prior history is insufficient;
- never consumes future rows from the same report window.

**Step 2: Run focused tests**

Run: `cargo test --test microstructure_research asof_reversal -- --exact`

Expected: PASS.

### Task 3: Separate realized report timing metadata

**Files:**
- Modify: `src/research/microstructure_edge.rs`
- Modify: `tests/microstructure_research.rs`

Add a report-kind field and explicit `signal_time`/`edge_available_time` metadata to the realized report serialization without breaking existing fields. Add a regression test proving the realized report is marked retrospective and the watcher finalization time is not treated as the signal timestamp.

Run: `cargo test --test microstructure_research forward_window_report -- --exact`

### Task 4: Add the dedicated CLI command

**Files:**
- Modify: `src/main/cli.rs`
- Modify: `src/main/dispatch.rs`
- Modify: `src/main/tests.rs`

Add `microstructure-asof-reversal` with the same input/window/quality options needed by the watcher and an output path. Keep `microstructure-edge` unchanged as the realized report command.

Write a CLI parsing test first, run it red, then implement dispatch and run it green.

### Task 5: Wire the watcher to emit two compressed artifacts

**Files:**
- Modify: `scripts/watch_microstructure_edge.sh`
- Modify: `tests/start_services_script.rs`
- Modify: `config.yaml` only if the existing research output template section supports a new configurable template

Add configurable templates for:

```text
microstructure_realized_edge_{window_start}_{window_end}.json.gz
microstructure_asof_reversal_{window_start}_{window_end}.json.gz
```

Run both commands after the same settlement gate. A failure in one report must be logged while the watcher continues to the other report and existing freeze/candidate paths.

Run: `bash -n scripts/watch_microstructure_edge.sh` and the focused startup script tests.

### Task 6: Verify behavior and preserve runtime boundaries

**Files:**
- No production files unless fixes are required by tests.

Run:

```bash
cargo fmt --check
cargo test --test microstructure_research
cargo test --test start_services_script
cargo test
```

Inspect the diff to confirm no Alpha, paper, or Live execution behavior changed. Do not run the report against live files as part of the unit-test change; use temporary fixtures only.
