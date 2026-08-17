# M4 Dual Phase Head Implementation Plan

> **For Claude:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task.

**Goal:** Train and evaluate an isolated M4 v2 model whose M2 head uses Z plus momentum and whose M3 head can use all 285 replay-verified historical distance rows without inventing missing volatility.

**Architecture:** Add a phase-specific recovery dataset and dual-head model beside the existing M4 v1 path. Preserve the recovery ledger's provenance grades, but derive trainability per head: M2 requires Z and M3 requires distance. Select reconstructed-row weights on development OOF only, then compare exact-only and blended dual-head models on one sealed exact holdout.

**Tech Stack:** Rust 2024, serde JSON artifacts, deterministic weighted logistic regression, clap CLI, cargo test.

---

### Task 1: Phase-specific recovery eligibility

**Files:**
- Modify: `src/research/ten_minute_m4/recovery.rs`
- Modify: `src/research/ten_minute_m4/mod.rs`
- Test: `tests/ten_minute_m4_recovery.rs`

**Step 1: Write the failing test**

Add a test proving that a replay-verified M3 row with finite `distance_to_strike_bps`, no Z and reason `missing_remaining_volatility` is eligible for the M3 distance head but not the M2 head. Also prove that an unavailable or rejected row is eligible for neither head.

**Step 2: Run test to verify it fails**

Run: `cargo test --test ten_minute_m4_recovery m3_distance_recovery_is_trainable_only_for_the_m3_head`

Expected: FAIL because the phase-specific eligibility API does not exist.

**Step 3: Write minimal implementation**

Add `M4RecoveryHead::{M2ZMomentum, M3Distance}` and `recovery_row_is_trainable_for_head`. Require:

```rust
match head {
    M2ZMomentum => row.phase == M2 && row.features.z_remaining.is_some(),
    M3Distance => row.phase == M3 && row.features.distance_to_strike_bps.is_some(),
}
```

Both branches must reject `Rejected`, `Unavailable`, non-finite core features and actionable rows. Do not infer volatility.

**Step 4: Run test to verify it passes**

Run: `cargo test --test ten_minute_m4_recovery`

Expected: all recovery tests PASS.

**Step 5: Commit**

```bash
git add src/research/ten_minute_m4/recovery.rs src/research/ten_minute_m4/mod.rs tests/ten_minute_m4_recovery.rs
git commit -m "feat: classify M4 recovery rows by phase head"
```

### Task 2: Dual-head recovery dataset

**Files:**
- Create: `src/research/ten_minute_m4/dual_head_dataset.rs`
- Modify: `src/research/ten_minute_m4/mod.rs`
- Test: `tests/ten_minute_m4_dual_head_dataset.rs`

**Step 1: Write the failing tests**

Cover these behaviors:

- an M3 partial recovery row with distance enters the blended M3 head dataset;
- it never enters M2;
- exact rows have weight 1.0 before per-event normalization and reconstructed/partial distance rows receive the configured recovery discount;
- every event's row weights sum to one;
- exact-only and blended artifacts remain deterministic and `actionable=false`.

**Step 2: Run tests to verify they fail**

Run: `cargo test --test ten_minute_m4_dual_head_dataset`

Expected: compile failure because the new dataset API is absent.

**Step 3: Write minimal implementation**

Define a versioned dataset with rows containing phase, optional Z, optional momentum, optional distance, source quality, target, label and normalized event weight. Materialize exact-only and exact-plus-recovered pairs from the ledger using the phase eligibility function. Keep `Partial` provenance for historical M3 rows while assigning the configured M3 recovery discount; do not change the original audit ledger.

**Step 4: Run focused tests**

Run: `cargo test --test ten_minute_m4_dual_head_dataset --test ten_minute_m4_recovery`

Expected: PASS.

**Step 5: Commit**

```bash
git add src/research/ten_minute_m4/dual_head_dataset.rs src/research/ten_minute_m4/mod.rs tests/ten_minute_m4_dual_head_dataset.rs
git commit -m "feat: materialize M4 dual head datasets"
```

### Task 3: Independent M2 and M3 probability heads

**Files:**
- Create: `src/research/ten_minute_m4/dual_head_model.rs`
- Modify: `src/research/ten_minute_m4/mod.rs`
- Test: `tests/ten_minute_m4_dual_head_model.rs`

**Step 1: Write the failing tests**

Build synthetic data where M2 outcome depends on Z and M3 outcome depends on distance. Assert that:

- fitting M2 rows changes only the M2 head;
- adding M3 rows changes only the M3 head;
- M3 prediction requires distance but not Z or volatility;
- M2 prediction requires Z and never reads M3 distance;
- model identity binds both heads and stays non-actionable.

**Step 2: Run tests to verify they fail**

Run: `cargo test --test ten_minute_m4_dual_head_model`

Expected: compile failure because the model API is absent.

**Step 3: Write minimal implementation**

Implement two separately normalized weighted logistic fits:

- M2 design: intercept, normalized Z, normalized momentum, momentum-missing flag.
- M3 design: intercept, normalized distance.

Store independent coefficients, means, scales and training counts in `M4DualHeadProbabilityModel`. Prediction dispatches strictly on the row phase.

**Step 4: Run focused tests**

Run: `cargo test --test ten_minute_m4_dual_head_model --test ten_minute_m4_model`

Expected: PASS with existing M4 v1 unchanged.

**Step 5: Commit**

```bash
git add src/research/ten_minute_m4/dual_head_model.rs src/research/ten_minute_m4/mod.rs tests/ten_minute_m4_dual_head_model.rs
git commit -m "feat: fit independent M4 phase heads"
```

### Task 4: Development-only weight selection and sealed holdout comparison

**Files:**
- Create: `src/research/ten_minute_m4/dual_head_training.rs`
- Modify: `src/research/ten_minute_m4/mod.rs`
- Test: `tests/ten_minute_m4_dual_head_training.rs`

**Step 1: Write the failing tests**

Assert that exact-only and blended models use identical latest exact holdout IDs, reconstructed M3 rows are training-only before the holdout boundary, weight selection uses development OOF only, and mutating holdout labels cannot change selected weight or fitted development models.

**Step 2: Run tests to verify they fail**

Run: `cargo test --test ten_minute_m4_dual_head_training`

Expected: compile failure because training comparison is absent.

**Step 3: Write minimal implementation**

Use chronological expanding folds separately fitted through the dual-head API while scoring a combined event-weighted diagnostic. Select recovery discount from `[0.10, 0.25, 0.50]` on development OOF Log Loss then Brier. Evaluate exact-only and blended models on the same120 exact events and report overall, M2 and M3 diagnostics plus stable blockers.

**Step 4: Run focused tests**

Run: `cargo test --test ten_minute_m4_dual_head_training --test ten_minute_m4_recovery_training`

Expected: PASS.

**Step 5: Commit**

```bash
git add src/research/ten_minute_m4/dual_head_training.rs src/research/ten_minute_m4/mod.rs tests/ten_minute_m4_dual_head_training.rs
git commit -m "feat: compare M4 dual head recovery training"
```

### Task 5: Isolated artifacts and CLI

**Files:**
- Modify: `src/main/cli.rs`
- Modify: `src/main/dispatch.rs`
- Modify: `src/main/tests.rs`
- Modify: `src/research/ten_minute_m4/dual_head_training.rs`
- Test: `tests/ten_minute_m4_cli.rs`

**Step 1: Write the failing tests**

Add `ten-minute-m4 train-dual-head --recovery-dir ... --holdout-events 120` and `dual-head-status`. Prove status is read-only, artifacts refuse overwrite, output states recovered M3 count explicitly and contains `RESEARCH ONLY`, `NO TRADE`, `actionable=false`.

**Step 2: Run tests to verify they fail**

Run: `cargo test --test ten_minute_m4_cli --bin trading_system ten_minute_m4_accepts_dual_head_commands`

Expected: FAIL because commands are absent.

**Step 3: Write minimal implementation**

Persist `m4_dual_head_training_comparison_v2.json`, exact and blended datasets, and both research models under the recovery run without touching M4 v1 files. Print exact/recovered M2 and M3 counts and matched holdout metrics.

**Step 4: Run focused tests**

Run: `cargo test --test ten_minute_m4_cli --test ten_minute_m4_dual_head_training --bin trading_system`

Expected: PASS.

**Step 5: Commit**

```bash
git add src/main src/research/ten_minute_m4 tests/ten_minute_m4_cli.rs
git commit -m "feat: expose isolated M4 dual head workflow"
```

### Task 6: Real-data run and release-safe verification

**Files:**
- Create: `artifacts/research_runs/ten_minute_m4_dual_head_<run-id>/` through the CLI
- Modify only if a test-first defect is discovered.

**Step 1: Run all focused M4 tests**

Run: `cargo test --test 'ten_minute_m4_*'`

Expected: all M4 tests PASS.

**Step 2: Run the real frozen recovery ledger**

Use `/Users/dongqing/trading_system/artifacts/research_runs/ten_minute_m4_recovery_v2_20260817_r2` as the immutable input. Require all 285 replay-verified M3 distance rows to be counted in the M3 recovered training cohort.

**Step 3: Train the isolated dual-head comparison**

Run the new CLI with a 120-event exact holdout. Record exact-only versus blended overall/M2/M3 Brier, Log Loss, ECE, AUC and high-confidence error.

**Step 4: Enforce the result gate**

Do not create an actionable candidate. If blended M3 or overall probability quality worsens, preserve the report with explicit blockers rather than promoting it.

**Step 5: Run complete verification**

Run: `cargo fmt --check && cargo test --all-targets`

Expected: exit 0; large explicitly ignored research tests may remain ignored.

**Step 6: Final commit if verification required fixes**

```bash
git add <only verified changed files>
git commit -m "fix: verify M4 dual head research workflow"
```
