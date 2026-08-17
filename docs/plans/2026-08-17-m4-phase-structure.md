# M4 Phase Structure Experiment Implementation Plan

> **For Claude:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task.

**Goal:** Add a deterministic development-only experiment that compares shared, phase-intercept, and phase-intercept-plus-distance-slope M4 structures on identical chronological OOF rows.

**Architecture:** Add a dedicated `ten_minute_m4::phase_structure` research module that projects the frozen feature vector for each nested recipe, refits every recipe inside the existing chronological folds, and selects L2 without opening the sealed holdout. Persist a separate immutable report and expose one research CLI command; do not change the production M4 candidate protocol or runtime behavior.

**Tech Stack:** Rust, serde/serde_json, existing M4 weighted logistic model, existing M4 probability diagnostics, clap CLI, cargo tests.

---

### Task 1: Freeze the phase-structure contract

**Files:**
- Create: `src/research/ten_minute_m4/phase_structure.rs`
- Modify: `src/research/ten_minute_m4/mod.rs`
- Test: `tests/ten_minute_m4_phase_structure.rs`

**Step 1: Write the failing test**

Add tests requiring `M4PhaseStructure::{Shared, PhaseIntercept, PhaseInterceptZSlope}` and asserting the active feature masks are respectively `[z, momentum, missing]`, plus phase, plus `z × phase`.

**Step 2: Run test to verify it fails**

Run: `cargo test --test ten_minute_m4_phase_structure feature_recipes_are_strictly_nested -- --exact`

Expected: compilation fails because the phase-structure API does not exist.

**Step 3: Write minimal implementation**

Implement the enum, stable string identifiers, feature projection, and public exports. Keep the original dataset immutable by cloning rows before projection.

**Step 4: Run test to verify it passes**

Run the same command and expect one passing test.

**Step 5: Commit**

Commit: `feat: freeze M4 phase structure recipes`

### Task 2: Compare structures on identical chronological folds

**Files:**
- Modify: `src/research/ten_minute_m4/phase_structure.rs`
- Test: `tests/ten_minute_m4_phase_structure.rs`

**Step 1: Write the failing tests**

Add deterministic synthetic-data tests requiring every recipe to reuse the exact folds from `train_m4_development`, preserve OOF keys and effective event weight, independently select from the frozen L2 grid, and leave all holdout IDs unscored.

**Step 2: Run tests to verify they fail**

Run: `cargo test --test ten_minute_m4_phase_structure`

Expected: compilation fails because comparison output and training functions do not exist.

**Step 3: Write minimal implementation**

Add `M4PhaseStructureResult`, `M4PhaseStructureComparison`, and `compare_m4_phase_structures`. For each recipe and L2, fit only prior fold rows, score only the fold validation rows, calculate existing weighted diagnostics, and select by `(log_loss, brier, grid_index)`.

**Step 4: Run tests to verify they pass**

Run the same command and expect all phase-structure tests to pass.

**Step 5: Commit**

Commit: `feat: compare M4 phase structures chronologically`

### Task 3: Persist an immutable development report

**Files:**
- Modify: `src/research/ten_minute_m4/phase_structure.rs`
- Test: `tests/ten_minute_m4_phase_structure.rs`

**Step 1: Write the failing test**

Require an immutable `m4_phase_structure_development.json` containing schema version, report hash, source and development dataset hashes, fold count, event/row counts, all recipe results, recommendation, and `actionable=false`. A second write must fail and no candidate file may be created.

**Step 2: Run test to verify it fails**

Run: `cargo test --test ten_minute_m4_phase_structure immutable_report_is_non_actionable_and_never_creates_candidate -- --exact`

Expected: compilation fails because persistence does not exist.

**Step 3: Write minimal implementation**

Use durable atomic JSON storage, hash the unsigned report, validate it on load, and refuse overwrite.

**Step 4: Run test to verify it passes**

Run the same command and expect one passing test.

**Step 5: Commit**

Commit: `feat: persist M4 phase structure evidence`

### Task 4: Expose the research CLI

**Files:**
- Modify: `src/main/cli.rs`
- Modify: `src/main/dispatch.rs`
- Test: `tests/ten_minute_m4_cli.rs`

**Step 1: Write the failing CLI test**

Require `ten-minute-m4 phase-structure --dataset <path> --output-dir <dir>` and a read-only `phase-structure-status`. Assert output says development OOF, research only, no trade, and never reports a candidate.

**Step 2: Run test to verify it fails**

Run: `cargo test --test ten_minute_m4_cli`

Expected: CLI rejects the new subcommands.

**Step 3: Write minimal implementation**

Load and validate the frozen dataset, run or load the separate report, and print compact overall plus M2/M3 diagnostics for every structure.

**Step 4: Run test to verify it passes**

Run the same command and expect all CLI tests to pass.

**Step 5: Commit**

Commit: `feat: expose M4 phase structure research CLI`

### Task 5: Run frozen real-data experiment and verify

**Files:**
- Create: `docs/research/2026-08-17-m4-phase-structure-results.md`

**Step 1: Run the real-data command**

Use `artifacts/research_runs/ten_minute_m4_20260817_dry_run_03/m4_dataset.json` and a new isolated output directory. Do not modify the frozen dataset or open the 120 holdout events.

**Step 2: Record exact evidence**

Document source hashes, 64 OOF events, 111 rows, effective weight, each structure's L2 and overall/M2/M3 metrics, the incumbent M4 reference, and whether phase differences provide stable probability improvement.

**Step 3: Run verification**

Run: `cargo fmt --check`

Run: `cargo test --test ten_minute_m4_phase_structure --test ten_minute_m4_model --test ten_minute_m4_training --test ten_minute_m4_cli`

Run: `cargo test --all-targets --all-features`

Expected: all tests pass; listener tests may require permission for local ephemeral ports.

**Step 4: Commit**

Commit: `docs: record M4 phase structure results`
