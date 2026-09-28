# Enable Failed-Retest V4 Collection Implementation Plan

> **For Claude:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task.

**Goal:** Freeze a prior-only failed-retest state threshold artifact and enable the V4 sidecar in the managed Shock OOS launcher.

**Architecture:** Add a Rust freezer that reads exact-local absorption episodes without outcome labels, records immutable provenance, and emits `failed_retest_thresholds.v1`. Update the launcher to validate and pass this artifact and an independent V4 output directory while preserving V3 collection.

**Tech Stack:** Rust, serde JSONL, SHA-256, Bash launcher contract tests.

---

### Task 1: Freeze threshold provenance and fit policy

**Files:**
- Modify: `crates/trading-research/src/failed_retest_oos.rs`
- Create: `crates/trading-research/src/bin/freeze_failed_retest_thresholds.rs`

1. Add a failing validation test for missing dataset hash, manifest hash, build hash, admitted rows, feature protocol, and fit policy.
2. Add the required fields to `FailedRetestThresholdsV1` and keep all existing transition tests green.
3. Add failing quantile/freezer tests proving rejected source rows are excluded and no settlement label is consumed.
4. Implement deterministic prior-only fitting and atomic immutable output.
5. Run focused library and freezer tests.

### Task 2: Enable the managed launcher

**Files:**
- Modify: `scripts/start_shock_candidate_oos_live.sh`
- Modify: `scripts/tests/test_shock_candidate_oos_live.sh`
- Modify: `docs/operations/shock-candidate-future-oos.md`

1. Extend the launcher contract test to require the V4 artifact, output directory, paired arguments, validation, and unchanged V3 directory.
2. Make the launcher fail closed when the artifact is absent or invalid.
3. Pass V4 arguments to validation and live execution.
4. Preserve source reuse and process-tree cleanup.
5. Run shell syntax and launcher contract tests.

### Task 3: Generate and verify the frozen artifact

**Files:**
- Create: `artifacts/research_runs/failed_retest_thresholds_v1_20260921_01/thresholds.json`

1. Build the Rust freezer.
2. Freeze from the prior exact-local dataset and manifest.
3. Validate the generated artifact with the OOS binary without starting collection.
4. Build release operator binaries and run focused regression tests.
