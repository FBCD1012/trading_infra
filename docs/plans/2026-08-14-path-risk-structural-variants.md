# PathRisk Structural Variants Implementation Plan

> **For Claude:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task.

**Goal:** Train and compare Path-Stable, Path-Shape, and Path-Pooled models for the remaining path to a fixed ten-minute settlement boundary, using pure-path validation only.

**Architecture:** Add a research-only structural-sweep module beside the existing PathRisk trainer. Deterministic feature recipes transform the current causal snapshot, chronological folds isolate entire event windows, and a pooled trainer shares coefficients across 120/180-second rows through phase interactions. Persist immutable candidate artifacts and one comparison report without changing the active PathRisk-v1 OOS runtime.

**Tech Stack:** Rust, serde JSON, clap, existing PathRisk dataset/model/metrics modules, cargo integration tests.

---

### Task 1: Deterministic Feature Recipes

**Files:**
- Create: `src/research/ten_minute_path_risk/structural_sweep.rs`
- Modify: `src/research/ten_minute_path_risk/mod.rs`
- Test: `tests/ten_minute_path_risk_structural_sweep.rs`

**Step 1: Write the failing tests**

Add tests asserting:

```rust
assert_eq!(PathRiskVariantKind::Stable.transformed_feature_names().len(), 8);
assert!(PathRiskVariantKind::Shape
    .transformed_feature_names()
    .contains(&"abs_price_change_60s_bps".to_string()));
assert!(PathRiskVariantKind::Pooled
    .transformed_feature_names()
    .contains(&"phase_seconds180".to_string()));
```

Also assert that a missing source value makes only its dependent derived terms
missing, and that transformations use no target or post-observation path field.

**Step 2: Run the test to verify it fails**

Run: `cargo test -q --test ten_minute_path_risk_structural_sweep feature_recipe`

Expected: FAIL because the structural-sweep API does not exist.

**Step 3: Implement the minimal feature-recipe API**

Create:

```rust
pub enum PathRiskVariantKind { Stable, Shape, Pooled }

pub struct PathRiskFeatureRecipe {
    pub kind: PathRiskVariantKind,
    pub source_feature_names: Vec<String>,
    pub transformed_feature_names: Vec<String>,
}

pub fn transform_path_risk_features(
    recipe: &PathRiskFeatureRecipe,
    phase: PathRiskPhase,
    raw_names: &[String],
    raw_values: &[Option<f64>],
) -> anyhow::Result<Vec<Option<f64>>>;
```

Stable selects the eight declared raw features. Shape adds absolute momentum,
momentum/CVD acceleration, and flow-alignment products. Pooled selects Stable
plus a phase indicator and phase-by-feature interactions. Validate exact source
names and propagate missingness causally.

**Step 4: Run focused tests**

Run: `cargo test -q --test ten_minute_path_risk_structural_sweep feature_recipe`

Expected: PASS.

**Step 5: Commit**

```bash
git add src/research/ten_minute_path_risk/structural_sweep.rs src/research/ten_minute_path_risk/mod.rs tests/ten_minute_path_risk_structural_sweep.rs
git commit -m "feat: add PathRisk structural feature recipes"
```

### Task 2: Shared Chronological Fold Planning

**Files:**
- Modify: `src/research/ten_minute_path_risk/structural_sweep.rs`
- Test: `tests/ten_minute_path_risk_structural_sweep.rs`

**Step 1: Write the failing tests**

Construct rows with both phases for the same event windows. Assert three
expanding folds, strict train/embargo/validation chronology, non-overlapping
window roles, and identical fold window IDs for all candidates and phases.

**Step 2: Run the test to verify it fails**

Run: `cargo test -q --test ten_minute_path_risk_structural_sweep chronological_folds`

Expected: FAIL because fold planning is missing.

**Step 3: Implement fold planning**

Add serializable `PathRiskStructuralFold` with training, embargo, and validation
window sets. Build up to three non-overlapping validation segments after at
least `min_training_windows`, preserving entire fixed ten-minute windows as the
independence unit. Fail explicitly if the dataset cannot support two useful
folds.

**Step 4: Run focused tests**

Run: `cargo test -q --test ten_minute_path_risk_structural_sweep chronological_folds`

Expected: PASS.

**Step 5: Commit**

```bash
git add src/research/ten_minute_path_risk/structural_sweep.rs tests/ten_minute_path_risk_structural_sweep.rs
git commit -m "feat: plan PathRisk structural validation folds"
```

### Task 3: Fit Stable And Shape Candidates

**Files:**
- Modify: `src/research/ten_minute_path_risk/training.rs`
- Modify: `src/research/ten_minute_path_risk/structural_sweep.rs`
- Test: `tests/ten_minute_path_risk_structural_sweep.rs`

**Step 1: Write the failing tests**

Assert Stable and Shape fit with L2=0.1, produce six excursion quantile heads
per phase, use identical fold windows, report mean Pinball loss and nominal
coverage error, and never create a blocker from first-side LogLoss.

**Step 2: Run the test to verify it fails**

Run: `cargo test -q --test ten_minute_path_risk_structural_sweep phase_specific_training`

Expected: FAIL because structural candidate training is absent.

**Step 3: Expose narrow trainer helpers**

Make only the phase-fit and pure-path evaluation helpers needed by the sibling
research module `pub(super)`. Keep existing `train_path_risk_model` behavior and
artifact schema unchanged.

**Step 4: Implement phase-specific candidate training**

Transform each fold's rows by recipe, fit with fixed L2=0.1, and evaluate upper
and lower P50/P80/P95 excursion Pinball losses against a featureless model.
Calculate joint P50/P80/P95 coverage and mean absolute nominal-coverage error.

**Step 5: Run focused and regression tests**

Run:

```bash
cargo test -q --test ten_minute_path_risk_structural_sweep phase_specific_training
cargo test -q --test ten_minute_path_risk_training
```

Expected: PASS.

**Step 6: Commit**

```bash
git add src/research/ten_minute_path_risk/training.rs src/research/ten_minute_path_risk/structural_sweep.rs tests/ten_minute_path_risk_structural_sweep.rs
git commit -m "feat: train PathRisk stable and shape variants"
```

### Task 4: Fit The Pooled Candidate

**Files:**
- Modify: `src/research/ten_minute_path_risk/training.rs`
- Modify: `src/research/ten_minute_path_risk/structural_sweep.rs`
- Test: `tests/ten_minute_path_risk_structural_sweep.rs`

**Step 1: Write the failing tests**

Assert the pooled fit consumes both phases in one training matrix, keeps the
same event window in one fold role, and returns phase-specific 480-second and
420-second predictions after applying the recorded phase recipe.

**Step 2: Run the test to verify it fails**

Run: `cargo test -q --test ten_minute_path_risk_structural_sweep pooled_training`

Expected: FAIL because pooled fitting is absent.

**Step 3: Implement pooled fitting**

Fit one transformed coefficient set across both phases for each target head.
Materialize compatible phase models with shared normalization/coefficients and
the correct phase/horizon metadata. Evaluate each phase separately and in
aggregate on the same fold validation windows.

**Step 4: Run focused tests**

Run: `cargo test -q --test ten_minute_path_risk_structural_sweep pooled_training`

Expected: PASS.

**Step 5: Commit**

```bash
git add src/research/ten_minute_path_risk/training.rs src/research/ten_minute_path_risk/structural_sweep.rs tests/ten_minute_path_risk_structural_sweep.rs
git commit -m "feat: train pooled-phase PathRisk variant"
```

### Task 5: Pure-Path Selection And Immutable Artifacts

**Files:**
- Modify: `src/research/ten_minute_path_risk/structural_sweep.rs`
- Test: `tests/ten_minute_path_risk_structural_sweep.rs`

**Step 1: Write the failing tests**

Assert blockers are emitted for aggregate improvement below 1%, either phase
not beating baseline, fewer than two improving folds, or excessive coverage
error. Assert first-side metrics cannot reject a candidate. Assert deterministic
candidate/sweep IDs, atomic new-directory persistence, and overwrite refusal.

**Step 2: Run the test to verify it fails**

Run: `cargo test -q --test ten_minute_path_risk_structural_sweep selection`

Expected: FAIL because reports and persistence are absent.

**Step 3: Implement report and artifact persistence**

Persist:

```text
path_stable/path_risk_structural_v1.json
path_shape/path_risk_structural_v1.json
path_pooled/path_risk_structural_v1.json
dataset_manifest_v1.json
structural_sweep_report_v1.json
```

All structures include `actionable=false`, the source identity, cutoff, recipe,
fold evidence, blockers, and content-derived identities. Use temporary sibling
directories and rename only after every file is durably created.

**Step 4: Run focused tests**

Run: `cargo test -q --test ten_minute_path_risk_structural_sweep selection`

Expected: PASS.

**Step 5: Commit**

```bash
git add src/research/ten_minute_path_risk/structural_sweep.rs tests/ten_minute_path_risk_structural_sweep.rs
git commit -m "feat: compare and persist PathRisk structural variants"
```

### Task 6: Standalone Structural-Sweep Command

**Files:**
- Modify: `src/main/cli.rs`
- Modify: `src/main/dispatch.rs`
- Modify: `src/main/tests.rs`
- Modify: `tests/ten_minute_path_risk_cli.rs`

**Step 1: Write the failing parser and command tests**

Test `ten-minute-path-risk structural-sweep`, default source/output paths,
fixed research-only behavior, compact Chinese output, and absence of terminal
UP/DOWN/trading decisions.

**Step 2: Run tests to verify they fail**

Run:

```bash
cargo test -q main::tests::parses_ten_minute_path_risk_structural_sweep
cargo test -q --test ten_minute_path_risk_cli
```

Expected: FAIL because the command is unknown.

**Step 3: Implement CLI dispatch and display**

Build the existing dataset with unchanged quality gates, train the three fixed
candidates, persist them immutably, and print per-candidate 120/180 Pinball,
baseline improvement, coverage, fold consistency, state, and blockers.

**Step 4: Run focused tests**

Run the two commands from Step 2.

Expected: PASS.

**Step 5: Commit**

```bash
git add src/main/cli.rs src/main/dispatch.rs src/main/tests.rs tests/ten_minute_path_risk_cli.rs
git commit -m "feat: add PathRisk structural sweep command"
```

### Task 7: Real Training, Evidence, And Full Verification

**Files:**
- Modify: `docs/plans/2026-08-14-path-risk-structural-variants-design.md`
- Create at runtime: `artifacts/research_runs/ten_minute_path_risk_structural_sweep_v1/`

**Step 1: Run focused verification**

Run:

```bash
cargo fmt --check
cargo test -q --test ten_minute_path_risk_structural_sweep
cargo test -q --test ten_minute_path_risk_training
cargo test -q --test ten_minute_path_risk_cli
```

Expected: PASS.

**Step 2: Build release and train on current data**

Run the release binary from the isolated worktree against absolute live-log
paths and persist into the immutable structural-sweep directory. Do not stop or
restart the active PathRisk OOS process.

Expected: all three candidate reports and the shared comparison report exist.

**Step 3: Record evidence**

Append exact source identity, cutoff, fold counts, per-phase/aggregate Pinball,
coverage, improvements, blockers, and the recommendation to the design doc.

**Step 4: Run full verification**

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
git add docs/plans/2026-08-14-path-risk-structural-variants-design.md
git commit -m "docs: record PathRisk structural sweep evidence"
```
