# Crowd Entry Dual Shadow Runtime Retirement Implementation Plan

> **For Claude:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task.

**Goal:** Remove the V5/V6 Dual Shadow comparison runtime while preserving independent V5 Monte Carlo, V6 Joint Path, historical data and read-only historical schema compatibility.

**Architecture:** Replace the executable Dual Shadow engine/recorder with a read-only archive schema module. Remove all runtime, settlement, recorder and configuration execution references, while leaving V5 and V6 controllers and Settlement Kernel adapters untouched. Lock the boundary with architecture and fixed-seed regressions.

**Tech Stack:** Rust, Serde, existing Crowd Entry Monte Carlo and Joint Path modules, Settlement Kernel, Cargo tests, refactor source metrics.

---

### Task 1: Freeze boundaries and create failing retirement tests

**Files:**
- Modify: `tests/architecture_boundaries.rs`
- Modify: `tests/crowd_entry_forecast_process.rs`
- Create: `tests/crowd_entry_dual_shadow_archive.rs`
- Modify: `docs/refactor/2026-08-17-milestones.md`

**Steps:**

1. Record `python3 scripts/refactor_metrics.py --baseline pre-refactor-20260817` and the 13 affected-file LOC total.
2. Add an architecture test requiring `dual_shadow_archive.rs`, forbidding `dual_shadow_controller`, `dual_shadow_recorder`, `register_dual_shadow_*`, and `evaluate_dual_shadow_frame` in production runtime/settlement files.
3. Add a process assertion that a new Crowd Entry run does not create `dual_shadow_*` outputs.
4. Add historical fixture tests that currently fail because `dual_shadow_archive` does not exist.
5. Run the focused tests and verify failures are caused by the still-present runtime chain/missing archive module.
6. Commit with `test: freeze dual shadow retirement boundary`.

### Task 2: Preserve historical schemas in a read-only archive module

**Files:**
- Create: `crates/trading-runtime/src/crowd_entry/dual_shadow_archive.rs`
- Modify: `crates/trading-runtime/src/crowd_entry/mod.rs`
- Modify: `tests/crowd_entry_dual_shadow_archive.rs`

**Steps:**

1. Move only versioned serialized types and schema constants needed to read historical state, evaluations, first-ready freezes, comparisons and settlements.
2. Add explicit read/validate helpers; do not add append, freeze, opportunity transition, settlement registration or runtime controller APIs.
3. Verify representative historical JSON/CSV-compatible records deserialize and reject unknown schema versions.
4. Run `cargo test --test crowd_entry_dual_shadow_archive` and relevant serde contract tests.
5. Commit with `refactor: preserve dual shadow archive schemas`.

### Task 3: Remove Dual Shadow probability and runtime execution

**Files:**
- Delete: `crates/trading-runtime/src/crowd_entry/runtime_probability/dual_shadow_runtime.rs`
- Modify: `crates/trading-runtime/src/crowd_entry/runtime_probability.rs`
- Modify: `crates/trading-runtime/src/crowd_entry/runtime.rs`
- Modify: `crates/trading-runtime/src/crowd_entry/runtime/snapshot_processing.rs`
- Modify: `crates/trading-runtime/src/crowd_entry/runtime/joint_path_processing.rs`

**Steps:**

1. Use the failing architecture test as RED.
2. Remove controller fields, config validation, initialization, recovery, reconciliation, evaluation and V5-reuse comparison flow.
3. Keep `evaluate_joint_path_frame` returning only its independent V6 lifecycle result; preserve floating-point order inside V6 simulation.
4. Keep the V5 Monte Carlo call and formal signal lifecycle unchanged in snapshot processing.
5. Run Crowd Entry probability, process, V5 fixed-seed and V6 lifecycle tests.
6. Commit with `refactor: remove dual shadow runtime execution`.

### Task 4: Remove Dual Shadow Settlement Kernel execution

**Files:**
- Modify: `crates/trading-runtime/src/crowd_entry/settlement.rs`
- Modify: `crates/trading-runtime/src/crowd_entry/settlement/monte_carlo_runtime.rs`
- Modify: `crates/trading-runtime/src/crowd_entry/settlement/resolution.rs`
- Modify: `crates/trading-runtime/src/crowd_entry/settlement/task_drafts.rs`

**Steps:**

1. Add/retain failing assertions forbidding new Dual Shadow task kinds and registrations.
2. Remove current-protocol Dual Shadow payload/result types, adapters, task drafts, resolution and registration methods.
3. Do not delete generic Settlement trace/check support; historical SQLite rows remain inspectable as stored JSON.
4. Run Crowd Entry settlement, Kernel restart, idempotency, late-price and end-to-end tests.
5. Commit with `refactor: retire dual shadow settlement execution`.

### Task 5: Remove writers, runtime state and active configuration

**Files:**
- Delete: `crates/trading-runtime/src/crowd_entry/dual_shadow.rs`
- Delete: `crates/trading-runtime/src/crowd_entry/dual_shadow_recorder.rs`
- Modify: `crates/trading-runtime/src/crowd_entry/journal.rs`
- Modify: `crates/trading-runtime/src/crowd_entry/recorder.rs`
- Modify: `crates/trading-runtime/src/config/crowd_entry.rs`
- Modify: `config.yaml`
- Modify: `crates/trading-runtime/src/crowd_entry/mod.rs`

**Steps:**

1. Remove active output paths, state store, writer and execution config fields.
2. Accept legacy `dual_shadow_*` YAML keys through an ignored compatibility structure/flattened compatibility boundary without exposing them as active settings.
3. Remove the four fields from the example configuration.
4. Prove old config parses, values do not affect runtime, and no Dual Shadow file is created.
5. Run config, recorder, journal, process and launcher tests.
6. Commit with `refactor: remove dual shadow persistence and config`.

### Task 6: Retire obsolete execution tests and verify independent V5/V6

**Files:**
- Delete: `tests/crowd_entry_dual_shadow_state.rs`
- Delete: `tests/crowd_entry_dual_shadow_observability.rs`
- Delete: `tests/crowd_entry_dual_shadow_process.rs`
- Delete: `tests/crowd_entry_dual_shadow_settlement.rs`
- Modify: `tests/crowd_entry_forecast_process.rs`
- Modify: `tests/architecture_boundaries.rs`
- Modify: `docs/refactor/retired-research-modules.md`
- Create: `docs/refactor/retired/2026-08-24-crowd-entry-dual-shadow-runtime.md`

**Steps:**

1. Delete only tests for removed executable behavior; retain/move historical schema assertions into the archive test.
2. Run V5 fixed-seed Monte Carlo and V6 Joint Path contract, replay, lifecycle and settlement regressions.
3. Run `cargo fmt --check`, `cargo check --workspace --all-targets`, `cargo test --workspace --all-targets`, and launcher tests.
4. Run `python3 scripts/refactor_metrics.py --baseline pre-refactor-20260817`.
5. Require at least 1,000 net production Rust lines removed in this batch and report raw/test changes separately.
6. Record the last commit, protocols, retained readers and recovery tag; commit with `refactor: complete dual shadow runtime retirement`.
