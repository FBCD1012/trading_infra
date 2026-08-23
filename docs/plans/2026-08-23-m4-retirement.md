# M4 Historical Research Retirement Implementation Plan

> **For Claude:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task.

**Goal:** Retire unsupported M4 research-production workflows while preserving Dual-head inference, Future OOS, frozen artifact loading, schemas, and terminal behavior.

**Architecture:** Keep `ten_minute_m4` as a narrow inference/OOS package. Remove historical training producers and their CLI surface from the outside inward, using architecture tests and the Rust compiler to prove no supported runtime path depends on them.

**Tech Stack:** Rust workspace, Clap CLI, Serde JSON, CSV golden tests, Cargo integration tests.

---

### Task 1: Lock the supported M4 surface

**Files:**
- Modify: `tests/architecture_boundaries.rs`
- Modify: `tests/ten_minute_m4_cli.rs`

1. Add a failing architecture test requiring `TenMinuteM4Command` to expose only `Oos`.
2. Add CLI assertions that `oos init|update|status` remain and retired commands are absent.
3. Run `cargo test --test architecture_boundaries m4` and `cargo test --test ten_minute_m4_cli`; verify failure because historical commands still exist.
4. Do not change production code in this task.

### Task 2: Remove retired CLI dispatch

**Files:**
- Modify: `crates/trading-research/src/command_cli/subcommands.rs`
- Modify: `crates/trading-research/src/command_dispatch/ten_minute/m4.rs`

1. Remove `Recover`, `RecoveryStatus`, `TrainRecovered`, `TrainDualHead`, `DualHeadStatus`, `Train`, `Status`, `PhaseStructure`, and `PhaseStructureStatus`.
2. Reduce M4 dispatch to the three OOS operations without changing their output functions.
3. Run the two Task 1 tests and verify they pass.
4. Commit the CLI retirement boundary.

### Task 3: Delete unreachable historical producers

**Files:**
- Delete when unreachable: `crates/trading-research/src/ten_minute_m4/artifact.rs`
- Delete when unreachable: `crates/trading-research/src/ten_minute_m4/baseline.rs`
- Delete when unreachable: `crates/trading-research/src/ten_minute_m4/dataset.rs`
- Delete when unreachable: `crates/trading-research/src/ten_minute_m4/dataset_v2.rs`
- Delete when unreachable: `crates/trading-research/src/ten_minute_m4/dual_head_training.rs`
- Delete when unreachable: `crates/trading-research/src/ten_minute_m4/phase_structure.rs`
- Delete when unreachable: `crates/trading-research/src/ten_minute_m4/recovery.rs`
- Delete when unreachable: `crates/trading-research/src/ten_minute_m4/recovery_artifact.rs`
- Delete when unreachable: `crates/trading-research/src/ten_minute_m4/recovery_training.rs`
- Delete when unreachable: `crates/trading-research/src/ten_minute_m4/report.rs`
- Delete when unreachable: `crates/trading-research/src/ten_minute_m4/training.rs`
- Modify: `crates/trading-research/src/ten_minute_m4/mod.rs`

1. Remove module declarations and exports for retired producers.
2. Run `cargo check --workspace --all-targets`; use compiler references to retain only types required by Dual-head inference/Future OOS.
3. Delete tests whose sole responsibility is producing retired artifacts; do not delete assertions covering retained model prediction or OOS behavior.
4. Re-run check until no supported owner references retired modules.

### Task 4: Preserve frozen model compatibility

**Files:**
- Modify if required: `crates/trading-research/src/ten_minute_m4/dual_head_model.rs`
- Modify if required: `crates/trading-research/src/ten_minute_m4/dual_head_dataset.rs`
- Test: `tests/ten_minute_m4_dual_head_model.rs`
- Test: `tests/ten_minute_m4_future_oos.rs`

1. Add or retain a fixture test deserializing and validating the current frozen Dual-head model schema.
2. Verify a fixed feature row produces the exact pre-retirement probability.
3. Verify Future OOS initialization still checks model bytes and artifact identity.
4. Do not alter coefficients, feature order, floating-point operation order, JSON fields, or CSV headers.

### Task 5: Record retirement and measure reduction

**Files:**
- Create: `docs/refactor/retired/2026-08-23-m4-historical-research.md`
- Modify: `docs/refactor/2026-08-17-milestones.md`

1. Record each removed module, supported replacement, last commit, protocol schemas, and recovery tag.
2. Run `python3 scripts/refactor_metrics.py --baseline 45f1c33`.
3. Require at least 1,500 production lines removed; target at least 2,500.
4. If below the hard floor, do not describe the batch as a reduction milestone.

### Task 6: Full regression and commit

1. Run `cargo fmt --check`.
2. Run `cargo check --workspace --all-targets`.
3. Run retained M4 model/OOS/CLI and launcher tests.
4. Run `cargo test --test architecture_boundaries`.
5. Run `cargo test --workspace --all-targets -- --skip foreground_command_isolated_registers_once_and_exits_on_first_sigint`.
6. Run `git diff --check` and confirm no data/artifact/log file changed.
7. Commit as one independently revertible M4 retirement milestone.

