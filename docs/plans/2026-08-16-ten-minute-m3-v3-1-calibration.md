# Ten-Minute M3 v3.1 Calibration Challenger Implementation Plan

> **For Claude:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task.

**Goal:** Add an isolated nested-time calibration challenger that compares Identity, Platt, Beta, and shrunk monotone piecewise mappings and refuses any candidate whose OOF ECE worsens.

**Architecture:** Extend the research-only `calibration_v3` module with versioned v3.1 method/artifact types and pure fit/inference functions. Selection occurs inside nested expanding chronological folds; a thin CLI exposes a separate `fit-v3-1` operation and writes only new v3.1 files.

**Tech Stack:** Rust 2024, serde, clap, anyhow, existing M2 metrics and durable atomic JSON persistence.

---

## Task 1: Versioned calibration methods and inference

**Files:**

- Modify: `src/research/ten_minute_m2/calibration_v3.rs`
- Modify: `src/research/ten_minute_m2/mod.rs`
- Create: `tests/ten_minute_m3_v3_1_calibration.rs`

Write failing tests for Identity, Platt, Beta, and piecewise inference,
monotonicity, boundary clipping, serialization, hashing, and permanent
non-actionability. Implement the minimum versioned method and artifact API.

Run: `cargo test --test ten_minute_m3_v3_1_calibration method_inference`

Commit: `feat: add M3 v3.1 calibration methods`

## Task 2: Regularized Beta and monotone piecewise fitting

**Files:**

- Modify: `src/research/ten_minute_m2/calibration_v3.rs`
- Modify: `tests/ten_minute_m3_v3_1_calibration.rs`

Write failing tests showing Beta learns asymmetric synthetic distortion,
piecewise fitting remains monotone with sparse bins, stronger priors shrink
toward Identity, and all fits are deterministic. Implement constrained,
regularized fits and validation.

Run: `cargo test --test ten_minute_m3_v3_1_calibration candidate_fitting`

Commit: `feat: fit nonlinear M3 v3.1 calibrators`

## Task 3: Nested chronological method selection

**Files:**

- Modify: `src/research/ten_minute_m2/calibration_v3.rs`
- Modify: `tests/ten_minute_m3_v3_1_calibration.rs`

Write failing tests proving inner labels select methods, outer labels cannot,
Identity wins when no method improves all gates, ECE-worse methods are
ineligible, folds are strictly causal, and repeated runs are identical.
Implement nested expanding folds, per-method reports, deterministic tie breaks,
and aggregate outer OOF metrics.

Run: `cargo test --test ten_minute_m3_v3_1_calibration nested_selection`

Commit: `feat: select M3 v3.1 with nested time OOF`

## Task 4: Fail-closed artifact workflow and reliability diagnostics

**Files:**

- Modify: `src/research/ten_minute_m2/calibration_v3.rs`
- Modify: `src/research/ten_minute_m2/mod.rs`
- Modify: `tests/ten_minute_m3_v3_1_calibration.rs`

Write failing tests for source filtering, conflicting duplicates, fresh output
directories, accepted/rejected persistence, reliability bins, exact source
identity binding, and no v3 path collision. Implement the v3.1 source workflow
and durable reports.

Run: `cargo test --test ten_minute_m3_v3_1_calibration artifact_workflow`

Commit: `feat: freeze isolated M3 v3.1 challenger`

## Task 5: Separate CLI and real-data dry run

**Files:**

- Modify: `src/main/cli.rs`
- Modify: `src/main/dispatch.rs`
- Modify: `src/main/tests.rs`
- Modify: `tests/ten_minute_m2_cli.rs`

Write parser and executable tests for `ten-minute-m2 calibrate-v3 fit-v3-1`.
Print nested OOF metrics, method selections, reliability blockers, cutoff, and
`研究专用 · 不可执行`. Run against the 415-event frozen development cohort in a
new output directory. Do not initialize future OOS unless every gate passes.

Commit: `feat: expose M3 v3.1 challenger CLI`

## Task 6: Verification

Run:

```bash
cargo fmt --check
cargo test --test ten_minute_m3_v3_1_calibration --test ten_minute_m3_v3_calibration --test ten_minute_m2_future_oos --test ten_minute_m2_training --test ten_minute_m2_cli
cargo test --all-targets --all-features
git diff --check
git status --short
```

Record the real-data result and any repository-wide pre-existing lint blocker.
Do not merge or replace v3 automatically.
