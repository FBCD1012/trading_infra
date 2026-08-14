# Path-Shape Quantile Calibration Implementation Plan

> **For Claude:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task.

**Goal:** Add a leakage-safe additive residual calibration experiment for Path-Shape upper/lower P50/P80/P95 excursion predictions and verify it on current real data.

**Architecture:** Add a research-only sibling module that reuses Path-Shape feature transformation and phase fitting, subdivides every outer training fold into causal base-fit/embargo/calibration slices, learns six residual offsets per phase, and compares calibrated versus raw predictions on untouched outer validation rows. Persist a separate immutable artifact and report, exposed through a standalone calibration command; do not change PathRisk-v1 or active OOS behavior.

**Tech Stack:** Rust, serde JSON, clap, existing PathRisk structural sweep/model/metrics modules, cargo integration tests.

---

### Task 1: Calibration Split And Offset Primitives

**Files:**
- Create: `src/research/ten_minute_path_risk/shape_calibration.rs`
- Modify: `src/research/ten_minute_path_risk/mod.rs`
- Test: `tests/ten_minute_path_shape_calibration.rs`

**Step 1: Write failing tests**

Test a public `plan_path_shape_calibration_slice` API using one structural outer
fold. Assert base-fit, inner embargo, calibration, outer embargo, and outer
validation window sets are pairwise isolated and strictly chronological. Test
that the trailing calibration slice is 20% of outer training with a 40-window
minimum.

Test `fit_excursion_calibration_offsets` on known actual/predicted values and
assert exact upper/lower P50/P80/P95 residual quantiles.

**Step 2: Verify RED**

Run: `cargo test -q --test ten_minute_path_shape_calibration calibration_primitives`

Expected: FAIL because the calibration module/API does not exist.

**Step 3: Implement minimal primitives**

Create serializable types:

```rust
pub struct PathShapeCalibrationSlice {
    pub base_training_windows: BTreeSet<String>,
    pub calibration_embargo_windows: BTreeSet<String>,
    pub calibration_windows: BTreeSet<String>,
    pub outer_validation_windows: BTreeSet<String>,
}

pub struct ExcursionQuantileOffsets {
    pub upper: [f64; 3],
    pub lower: [f64; 3],
}

pub struct PathShapePhaseCalibration {
    pub phase: PathRiskPhase,
    pub offsets: ExcursionQuantileOffsets,
}
```

Use empirical residual quantiles at 0.50, 0.80, and 0.95. Validate finite
values, non-empty slices, and complete ten-minute windows.

**Step 4: Verify GREEN**

Run the command from Step 2. Expected: PASS.

**Step 5: Commit**

```bash
git add src/research/ten_minute_path_risk/shape_calibration.rs src/research/ten_minute_path_risk/mod.rs tests/ten_minute_path_shape_calibration.rs
git commit -m "feat: add Path-Shape calibration primitives"
```

### Task 2: Calibrated Prediction And Outer-Fold Evaluation

**Files:**
- Modify: `src/research/ten_minute_path_risk/structural_sweep.rs`
- Modify: `src/research/ten_minute_path_risk/shape_calibration.rs`
- Test: `tests/ten_minute_path_shape_calibration.rs`

**Step 1: Write failing tests**

Test `apply_excursion_calibration` for non-negative monotonic P50/P80/P95
outputs while leaving touch curves, extreme times, and first-side probabilities
unchanged. Test a full synthetic outer fold and assert the base model sees only
base-fit windows, offsets see only calibration windows, and raw/calibrated
metrics use only outer validation windows.

**Step 2: Verify RED**

Run: `cargo test -q --test ten_minute_path_shape_calibration calibrated_prediction`

Expected: FAIL because calibrated evaluation is missing.

**Step 3: Expose narrow research helpers**

Make the existing Path-Shape row transformation and phase/window filtering
helpers `pub(super)` without changing public PathRisk-v1 training or inference.

**Step 4: Implement calibrated evaluation**

For every outer fold and phase:

1. transform raw rows with the Path-Shape recipe;
2. fit fixed-L2=0.1 heads on base-fit rows;
3. predict calibration rows and learn six residual offsets;
4. predict untouched outer validation rows;
5. compute raw and calibrated Pinball and P50/P80/P95 joint coverage.

Return explicit counts and window identities in each fold report.

**Step 5: Verify GREEN And Regression**

Run:

```bash
cargo test -q --test ten_minute_path_shape_calibration calibrated_prediction
cargo test -q --test ten_minute_path_risk_structural_sweep
cargo test -q --test ten_minute_path_risk_training
```

Expected: PASS.

**Step 6: Commit**

```bash
git add src/research/ten_minute_path_risk/structural_sweep.rs src/research/ten_minute_path_risk/shape_calibration.rs tests/ten_minute_path_shape_calibration.rs
git commit -m "feat: evaluate calibrated Path-Shape folds"
```

### Task 3: Selection, Frozen Artifact, And Immutable Persistence

**Files:**
- Modify: `src/research/ten_minute_path_risk/shape_calibration.rs`
- Test: `tests/ten_minute_path_shape_calibration.rs`

**Step 1: Write failing tests**

Test blockers for aggregate improvement below 1%, either phase failing its
baseline, fewer than two improving folds, any fold-phase coverage error above
8%, and calibrated aggregate Pinball exceeding raw Path-Shape by more than
0.5%. Assert no first-side blocker exists. Test deterministic IDs and immutable
new-directory persistence with overwrite refusal.

**Step 2: Verify RED**

Run: `cargo test -q --test ten_minute_path_shape_calibration calibration_selection`

Expected: FAIL because selection and persistence are missing.

**Step 3: Implement output and blockers**

Add `PathShapeCalibrationOutput` containing source/cutoff/config identity, raw
and calibrated fold reports, final frozen Path-Shape model, final phase offsets,
state, blockers, and `actionable=false`. Refit the final base model and offsets
using the declared trailing calibration chronology. Calculate all IDs from
serialized content.

**Step 4: Implement atomic persistence**

Persist into a new directory:

```text
path_shape_calibrated_v1.json
dataset_manifest_v1.json
calibration_report_v1.json
```

Write to a temporary sibling directory, refuse existing destinations, and
rename only after every file succeeds.

**Step 5: Verify GREEN**

Run the command from Step 2. Expected: PASS.

**Step 6: Commit**

```bash
git add src/research/ten_minute_path_risk/shape_calibration.rs tests/ten_minute_path_shape_calibration.rs
git commit -m "feat: persist calibrated Path-Shape candidate"
```

### Task 4: Standalone Calibration Command

**Files:**
- Modify: `src/main/cli.rs`
- Modify: `src/main/dispatch.rs`
- Modify: `src/main/tests.rs`
- Modify: `tests/ten_minute_path_risk_cli.rs`

**Step 1: Write failing parser and integration tests**

Test `ten-minute-path-risk calibrate-shape`, default L2=0.1, three folds, 20%
calibration fraction, 40 minimum calibration windows, unchanged 1%/8%/0.5%
gates, compact Chinese raw-versus-calibrated output, and absence of UP/DOWN or
trade decisions.

**Step 2: Verify RED**

Run:

```bash
cargo test -q --bin trading_system parses_ten_minute_path_shape_calibration
cargo test -q --test ten_minute_path_risk_cli standalone_shape_calibration
```

Expected: FAIL because the command is unknown.

**Step 3: Implement dispatch and display**

Build the unchanged PathRisk dataset, train/validate calibration, persist the
immutable output, and print per-phase raw/calibrated Pinball, improvement,
coverage, maximum fold-phase coverage error, state, and blockers.

**Step 4: Verify GREEN**

Run the two commands from Step 2. Expected: PASS.

**Step 5: Commit**

```bash
git add src/main/cli.rs src/main/dispatch.rs src/main/tests.rs tests/ten_minute_path_risk_cli.rs
git commit -m "feat: add Path-Shape calibration command"
```

### Task 5: Real-Data Validation And Full Verification

**Files:**
- Modify: `docs/plans/2026-08-15-path-shape-quantile-calibration-design.md`
- Create at runtime: `artifacts/research_runs/ten_minute_path_shape_calibration_v1/`

**Step 1: Focused verification**

Run:

```bash
cargo fmt --check
cargo test -q --test ten_minute_path_shape_calibration
cargo test -q --test ten_minute_path_risk_structural_sweep
cargo test -q --test ten_minute_path_risk_cli
```

Expected: PASS.

**Step 2: Build release and validate current data**

Run `calibrate-shape` from the isolated worktree against absolute active-log
paths, writing the new immutable calibration directory. Do not restart or alter
the current OOS runtime.

**Step 3: Record exact evidence**

Append source identity, cutoff, base/calibration/validation counts, offsets,
raw/calibrated Pinball and coverage, blockers, and recommendation to the design
document.

**Step 4: Full verification**

Run:

```bash
cargo fmt --check
cargo test -q
python3 scripts/tests/test_ten_minute_path_risk_dashboard.py
bash scripts/tests/test_ten_minute_path_risk_launcher.sh
bash -n scripts/start_ten_minute_path_risk.sh
git diff --check
```

Expected: PASS.

**Step 5: Commit evidence**

```bash
git add docs/plans/2026-08-15-path-shape-quantile-calibration-design.md
git commit -m "docs: record Path-Shape calibration evidence"
```
