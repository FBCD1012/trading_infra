# Ten-Minute M0 Model Selection Repair Implementation Plan

> **For Claude:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task.

**Goal:** Replace the unstable single full-GAM training path with leakage-safe candidate selection, OOF calibration, and fail-closed no-winner behavior.

**Architecture:** Train core-linear, all-linear, and full-GAM candidates on the first chronological cohort. Calibrate each from expanding OOF predictions, select only on the middle cohort, and reserve sealed/future OOS strictly for validation. Persist only a candidate that beats constant and raw structural benchmarks.

**Tech Stack:** Rust, serde JSON artifacts, deterministic weighted logistic fitting, chronological CSV research data, Cargo integration tests.

---

### Task 1: Define auditable candidate families

**Files:**
- Modify: `src/alpha/ten_minute_m0_probability.rs`
- Modify: `src/research/ten_minute_m0_probability.rs`
- Test: `tests/ten_minute_m0_training.rs`

**Step 1: Write the failing test**

Add a test that freezes the same rows for `core_linear`, `all_linear`, and
`full_gam`, then asserts deterministic family ordering and strictly increasing
encoded width.

**Step 2: Run test to verify it fails**

Run: `cargo test --test ten_minute_m0_training candidate_families_have_deterministic_complexity -- --exact`

Expected: FAIL because candidate families and family-aware feature freezing do
not exist.

**Step 3: Write minimal implementation**

Add a serializable `M0CandidateFamily` enum, the fixed core feature list, and a
family-aware feature freezer. Linear families use no knots while preserving
numeric missingness columns. Record the selected family in
`M0TrainingSummary` with a serde default for test compatibility.

**Step 4: Run test to verify it passes**

Run: `cargo test --test ten_minute_m0_training candidate_families_have_deterministic_complexity -- --exact`

Expected: PASS.

**Step 5: Commit**

Run: `git add src/alpha/ten_minute_m0_probability.rs src/research/ten_minute_m0_probability.rs tests/ten_minute_m0_training.rs && git commit -m "feat: define M0 candidate model ladder"`

### Task 2: Fit calibration from expanding OOF logits

**Files:**
- Modify: `src/research/ten_minute_m0_probability.rs`
- Test: `tests/ten_minute_m0_training.rs`

**Step 1: Write the failing tests**

Add tests proving that OOF calibration is deterministic, has a positive slope
on a learnable sequence, and is unchanged when selection or sealed labels are
modified.

**Step 2: Run tests to verify they fail**

Run: `cargo test --test ten_minute_m0_training oof_calibration -- --nocapture`

Expected: FAIL because Platt currently fits the middle chronological window.

**Step 3: Write minimal implementation**

Return raw OOF logits with their outcomes from expanding folds. Fit ridge Platt
from those logits, require finite positive slope, and set `trained_through_ms`
to the training cutoff. Do not consume selection or sealed labels.

**Step 4: Run tests to verify they pass**

Run: `cargo test --test ten_minute_m0_training oof_calibration -- --nocapture`

Expected: PASS.

**Step 5: Commit**

Run: `git add src/research/ten_minute_m0_probability.rs tests/ten_minute_m0_training.rs && git commit -m "fix: calibrate M0 candidates from expanding OOF"`

### Task 3: Select the simplest real winner

**Files:**
- Modify: `src/research/ten_minute_m0_probability.rs`
- Modify: `src/research/ten_minute_m0_validation.rs`
- Test: `tests/ten_minute_m0_training.rs`
- Test: `tests/ten_minute_m0_validation.rs`

**Step 1: Write the failing tests**

Add one sequence where a compact signal remains stable but nuisance features
make the full GAM unstable, and one no-signal sequence. Assert that the compact
candidate wins the first and no candidate wins the second. Assert that changing
sealed labels never changes the selected family or artifact.

**Step 2: Run tests to verify they fail**

Run: `cargo test --test ten_minute_m0_training candidate_selection -- --nocapture`

Expected: FAIL because the trainer always returns the full GAM.

**Step 3: Write minimal implementation**

Score each calibrated candidate on the selection cohort. Calculate candidate,
constant, and raw structural Brier and Log Loss. Reject candidates that do not
strictly beat both benchmarks on both scores. Sort survivors by Brier, Log
Loss, then family complexity. Return a structured audit when none survive.

**Step 4: Run tests to verify they pass**

Run: `cargo test --test ten_minute_m0_training candidate_selection -- --nocapture`

Expected: PASS.

**Step 5: Commit**

Run: `git add src/research/ten_minute_m0_probability.rs src/research/ten_minute_m0_validation.rs tests/ten_minute_m0_training.rs tests/ten_minute_m0_validation.rs && git commit -m "fix: select M0 models on chronological evidence"`

### Task 4: Fail closed without overwriting artifacts

**Files:**
- Modify: `src/app/ten_minute_m0_cli.rs`
- Modify: `src/main/dispatch.rs`
- Test: `tests/ten_minute_m0_cli.rs`

**Step 1: Write the failing tests**

Add a CLI test with pre-existing sentinel artifacts and no-signal training data.
Assert that training prints the candidate audit, returns the documented
no-winner result, and leaves every sentinel byte unchanged.

**Step 2: Run test to verify it fails**

Run: `cargo test --test ten_minute_m0_cli no_winner_preserves_existing_artifacts -- --exact`

Expected: FAIL because the current trainer has no candidate audit path.

**Step 3: Write minimal implementation**

Format a concise candidate table. Persist the selected model and validation
state only after selection succeeds. Treat no-winner as a research rejection
with explicit reasons and never replace configured artifacts.

**Step 4: Run test to verify it passes**

Run: `cargo test --test ten_minute_m0_cli no_winner_preserves_existing_artifacts -- --exact`

Expected: PASS.

**Step 5: Commit**

Run: `git add src/app/ten_minute_m0_cli.rs src/main/dispatch.rs tests/ten_minute_m0_cli.rs && git commit -m "fix: preserve M0 artifacts when no model wins"`

### Task 5: Real-data dry run and regression verification

**Files:**
- Modify: `docs/operations/ten-minute-m0-probability.md`
- Test: existing M0 and full Cargo suites

**Step 1: Run focused tests**

Run: `cargo test --test ten_minute_m0_training && cargo test --test ten_minute_m0_validation && cargo test --test ten_minute_m0_cli && cargo test --test ten_minute_m0_runtime`

Expected: all PASS.

**Step 2: Run latest real-data dry run**

Create an explicit `/private/tmp/ten-minute-m0-repair.XXXXXX` directory and run
`ten-minute-m0-train` against
`/Users/dongqing/trading_system/logs/ten_minute_pricing_markouts_v4.csv` with all
output paths inside that directory.

Expected: either an auditable selected family or an auditable no-winner result;
never a misleading promoted candidate. Record rows, split counts, candidate
metrics, family, and all blockers.

**Step 3: Update operations evidence**

Document the new dry-run result and explain that no-winner is expected when no
candidate beats both benchmarks.

**Step 4: Run complete verification**

Run: `cargo fmt --check && cargo test && cargo build --release && git diff --check`

Expected: all commands exit 0.

**Step 5: Commit**

Run: `git add docs/operations/ten-minute-m0-probability.md && git commit -m "docs: record repaired M0 model selection evidence"`

