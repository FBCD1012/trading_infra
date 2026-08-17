# Retire M4 Post-Pair Implementation Plan

> **For Claude:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task.

**Goal:** Remove the unsuccessful `T* -> T*+600s` M4 Post-Pair experiment while preserving its data in a verified archive and leaving fixed-window M4, M2, and M3 unchanged.

**Architecture:** Remove only symbols and files whose protocol is `ten-minute-m4-post-pair-*`; retain the original `ten_minute_m4` dataset, model, recovery, dual-head, phase-structure, training, and reporting paths. Archive ignored runtime outputs before deletion, then prove through CLI and regression tests that only the retired research surface disappeared.

**Tech Stack:** Rust, clap, Bash, tar/gzip, Cargo tests, Git.

---

### Task 1: Archive Post-Pair runtime and training outputs

**Files:**
- Archive source: `/Users/dongqing/trading_system/logs/ten_minute_m4_post_pair_oos_v1`
- Archive source: `/Users/dongqing/trading_system/.worktrees/ten-minute-m4-unified/artifacts/research_runs/ten_minute_m4_post_pair_v1_20260817`
- Create: `/Users/dongqing/trading_system/artifacts/runtime_resets/<run_id>/m4_post_pair_retired.tar.gz`
- Create: `/Users/dongqing/trading_system/artifacts/runtime_resets/<run_id>/m4_post_pair_retired.sha256`

**Step 1: Resolve and list the exact sources**

Run `find` separately against the two exact source directories. Record whether each exists and its size. Do not broaden the target with globs.

**Step 2: Create the compressed archive**

Use `tar -czf` with explicit `-C` roots and explicit directory names so the archive contains both the live shadow output and the frozen training run without absolute paths.

**Step 3: Verify the archive before deletion**

Run `gzip -t`, `tar -tzf`, and `shasum -a 256`. Expected: gzip exits zero, both source directory names appear in the listing, and the checksum file is non-empty.

**Step 4: Remove only the verified uncompressed sources**

Delete the two exact source directories. Re-run `test ! -e` for both and `tar -tzf` for the archive. Expected: sources absent and archive still readable.

### Task 2: Freeze the desired CLI contract with a failing test

**Files:**
- Modify: `tests/ten_minute_m4_cli.rs`

**Step 1: Write the failing test**

Add a test that runs `trading_system ten-minute-m4 --help` and requires:

```rust
assert!(stdout.contains("train"));
assert!(stdout.contains("status"));
assert!(!stdout.contains("train-post-pair"));
assert!(!stdout.contains("post-pair-status"));
assert!(!stdout.contains("shadow"));
```

The positive assertions protect the fixed-window M4 CLI while the negative assertions define retirement.

**Step 2: Run the test to verify it fails**

Run: `cargo test --test ten_minute_m4_cli help_keeps_fixed_window_and_retires_post_pair -- --exact`

Expected: FAIL because the current help still exposes Post-Pair commands.

**Step 3: Commit the red test**

```bash
git add tests/ten_minute_m4_cli.rs
git commit -m "test: define M4 post-pair retirement"
```

### Task 3: Remove Post-Pair CLI and dispatch behavior

**Files:**
- Modify: `src/main.rs`
- Modify: `src/main/cli.rs`
- Modify: `src/main/dispatch.rs`
- Modify: `src/main/tests.rs`
- Modify: `tests/ten_minute_m4_cli.rs`

**Step 1: Remove the retired command variants**

Delete `TrainPostPair`, `PostPairStatus`, `Shadow`, and `TenMinuteM4ShadowCommand`. Keep all original fixed-window variants, including `Train`, `Status`, recovery, dual-head, and phase-structure commands.

**Step 2: Remove only matching dispatch arms and imports**

Remove calls into `train_m4_post_pair`, `load_m4_post_pair_training_report`, and Post-Pair shadow initialization/update/status. Do not change the remaining M4 match arms.

**Step 3: Remove retired parser tests**

Delete the positive parser tests for the three retired surfaces while keeping original M4 parser tests.

**Step 4: Run focused tests**

Run: `cargo test --test ten_minute_m4_cli help_keeps_fixed_window_and_retires_post_pair -- --exact && cargo test main::tests::ten_minute_m4`

Expected: PASS.

**Step 5: Commit**

```bash
git add src/main.rs src/main/cli.rs src/main/dispatch.rs src/main/tests.rs tests/ten_minute_m4_cli.rs
git commit -m "refactor: retire M4 post-pair CLI"
```

### Task 4: Remove Post-Pair research modules

**Files:**
- Delete: `src/research/ten_minute_m4/post_pair_dataset.rs`
- Delete: `src/research/ten_minute_m4/post_pair_model.rs`
- Delete: `src/research/ten_minute_m4/post_pair_training.rs`
- Delete: `src/research/ten_minute_m4/post_pair_shadow.rs`
- Modify: `src/research/ten_minute_m4/mod.rs`
- Modify: `src/research/ten_minute_m4/dual_head_model.rs`
- Delete: `tests/ten_minute_m4_post_pair_dataset.rs`
- Delete: `tests/ten_minute_m4_post_pair_model.rs`
- Delete: `tests/ten_minute_m4_post_pair_training.rs`
- Delete: `tests/ten_minute_m4_post_pair_shadow.rs`

**Step 1: Remove module declarations and public exports**

Delete only `post_pair_*` module declarations and re-exports from `mod.rs`.

**Step 2: Remove the Post-Pair-only fitting helper**

Revert the `dual_head_model.rs` addition that exists only to expose weighted logistic fitting to `post_pair_model.rs`. Preserve every API used by fixed-window dual-head training.

**Step 3: Delete implementation and dedicated tests**

Use an explicit patch listing all eight Post-Pair source/test files; do not delete any generic M4 file.

**Step 4: Prove no compiled references remain**

Run: `rg -n "post_pair|PostPair|POST_PAIR" src tests`

Expected: no matches.

**Step 5: Run fixed-window M4 tests**

Run: `cargo test --test ten_minute_m4_dataset --test ten_minute_m4_model --test ten_minute_m4_training --test ten_minute_m4_artifact --test ten_minute_m4_baseline --test ten_minute_m4_cli`

Expected: PASS.

**Step 6: Commit**

```bash
git add src/research/ten_minute_m4 src tests
git commit -m "refactor: remove M4 post-pair research modules"
```

### Task 5: Remove the launcher and retire its documentation

**Files:**
- Delete: `scripts/start_ten_minute_m4_shadow.sh`
- Delete: `scripts/tests/test_ten_minute_m4_shadow_launcher.sh`
- Modify: `tests/start_services_script.rs`
- Delete: `docs/plans/2026-08-17-m4-post-pair-ten-minute-shadow.md`
- Modify: `docs/research/2026-08-17-m4-post-pair-training-results.md`

**Step 1: Add a launcher-absence assertion**

Replace the Post-Pair launcher syntax/contract test with:

```rust
assert!(!project_root.join("scripts/start_ten_minute_m4_shadow.sh").exists());
```

Run the focused test before deleting the script. Expected: FAIL because the launcher still exists.

**Step 2: Delete the launcher and its Bash test**

Remove only the two Post-Pair launcher files, then rerun the focused Rust test. Expected: PASS.

**Step 3: Retire documentation without erasing the audit**

Delete the superseded implementation plan. Add a notice at the top of the training audit stating that the experiment was retired, its executable paths were removed, and the file is retained only as negative research evidence.

**Step 4: Search for stale operational instructions**

Run: `rg -n "start_ten_minute_m4_shadow|train-post-pair|post-pair-status|ten-minute-m4 shadow" scripts src tests docs`

Expected: no operational references; historical audit wording may mention retired command names only when explicitly labeled historical.

**Step 5: Commit**

```bash
git add scripts tests/start_services_script.rs docs
git commit -m "docs: retire M4 post-pair experiment"
```

### Task 6: Full verification and strategy-impact audit

**Files:**
- Verify only; no planned production edits.

**Step 1: Run formatting and focused regression**

Run: `cargo fmt --all -- --check`

Run the fixed-window M4, M2, and M3-related test targets selected by `rg --files tests | rg 'ten_minute_m[234]'`.

Expected: PASS.

**Step 2: Run the complete repository suite**

Run: `cargo test --all-targets --quiet`

Expected: PASS, with only explicitly ignored large research tests skipped.

**Step 3: Audit the final diff**

Run: `git diff --check`, `git status --short`, and `git diff <design-commit>..HEAD -- src/research/ten_minute_m4 src/main scripts tests docs`.

Confirm that no live Alpha, paper strategy, liquidity, M2, M3, or fixed-window M4 decision behavior changed.

**Step 4: Commit any verification-only documentation correction**

Only if required:

```bash
git add <exact-files>
git commit -m "docs: finalize M4 post-pair retirement"
```
