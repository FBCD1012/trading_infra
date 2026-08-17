# Research Worktree Integration Implementation Plan

> **For Claude:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task.

**Goal:** Integrate the completed M3 calibration and committed Dynamic Path features with the already verified fixed-window M4 branch, fast-forward local `main`, and safely reduce redundant worktrees.

**Architecture:** Use `codex/ten-minute-m4-unified` as the integration tip because it already contains the identical Crowd Entry/Path-Shape base. Merge the two independent descendants in sequence, preserve both sides of narrow CLI/module conflicts, validate after every merge, then update `main` only after the complete suite passes.

**Tech Stack:** Git worktrees, Rust, clap, Cargo tests, Bash.

---

### Task 1: Merge isolated M3 calibration

**Files expected to overlap:**
- `src/main.rs`
- `src/main/cli.rs`
- `src/main/dispatch.rs`
- `src/main/tests.rs`
- `src/research/ten_minute_m2/mod.rs`
- `tests/ten_minute_m2_cli.rs`

**Step 1: Verify both worktrees are safe**

Run `git status --short` in the M4 and M3 worktrees. Expected: both clean.

**Step 2: Merge the M3 branch**

Run from the M4 worktree:

```bash
git merge --no-ff codex/m3-v3-calibration
```

**Step 3: Resolve conflicts by preserving both command families**

For each conflicted file, compare stages with `git diff --ours`, `git diff --theirs`, and `git diff --base`. Keep all fixed-window M4 commands and all isolated M3 v3/v3.1 calibration commands. Do not enable actionable output or change release gates.

**Step 4: Verify focused behavior**

Run:

```bash
cargo test --test ten_minute_m3_v3_calibration \
  --test ten_minute_m3_v3_1_calibration \
  --test ten_minute_m2_cli \
  --test ten_minute_m4_cli
```

Expected: all tests pass.

**Step 5: Complete the merge commit**

If Git paused for conflicts, stage only resolved files and commit with:

```bash
git commit -m "merge: integrate M3 calibration with fixed-window M4"
```

### Task 2: Merge committed Dynamic Path features

**Files expected to overlap:**
- `src/research/ten_minute_path_risk/mod.rs`

**Protected file:**
- `/Users/dongqing/trading_system/.worktrees/dynamic-path-v2/tests/ten_minute_dynamic_path_model.rs` remains untracked and must not be staged, moved, or deleted.

**Step 1: Record the protected draft identity**

Run `shasum -a 256` on the untracked test and record its status before merging.

**Step 2: Merge only committed branch history**

Run from the M4 integration worktree:

```bash
git merge --no-ff codex/dynamic-path-v2
```

Git merges commits, so the untracked draft is not included.

**Step 3: Resolve module export overlap additively**

Preserve existing Path-Shape exports and add the committed `dynamic_features` module/exports. Do not add immediate-scale model symbols from the untracked draft.

**Step 4: Verify focused behavior**

Run:

```bash
cargo test --test ten_minute_dynamic_path_features \
  --test ten_minute_path_risk_model \
  --test ten_minute_path_risk_future_oos
```

Expected: all committed feature tests pass.

**Step 5: Verify the protected draft is unchanged**

Recompute its SHA-256 and confirm the Dynamic Path worktree still reports it as untracked.

### Task 3: Verify the integrated branch

**Step 1: Run formatting checks**

Run: `cargo fmt --all -- --check`

Expected: exit zero.

**Step 2: Run the combined probability/path regression**

Run all committed `ten_minute_m2`, `ten_minute_m3`, `ten_minute_m4`, and `ten_minute_dynamic_path_features` Rust test targets.

Expected: all pass.

**Step 3: Run the complete repository suite**

Run: `cargo test --all-targets --quiet`

Expected: exit zero; only explicitly ignored large research tests may remain ignored.

**Step 4: Audit strategy impact and branch containment**

Confirm that the integration changes only combine already committed research paths, all probability artifacts remain non-actionable, and the integration tip contains `b340616`, `36c1cd9`, and `8516950`.

### Task 4: Fast-forward main and clean redundant worktrees

**Step 1: Recheck the main worktree**

Confirm `/Users/dongqing/trading_system` has no tracked modifications. Preserve every untracked artifact path.

**Step 2: Fast-forward local main**

From the main worktree, check out `main` and run:

```bash
git merge --ff-only codex/ten-minute-m4-unified
```

Expected: `main` points to the verified integration tip with no conflict.

**Step 3: Verify the merged result**

Run `cargo fmt --all -- --check` and `cargo test --all-targets --quiet` from the main worktree.

Expected: exit zero.

**Step 4: Remove only fully merged clean worktrees**

After checking containment and cleanliness, remove the M3, duplicate Path-Shape, and M4 worktrees. Delete their local branches only after `git merge-base --is-ancestor <branch> main` succeeds.

Keep `/Users/dongqing/trading_system/.worktrees/dynamic-path-v2` and `codex/dynamic-path-v2` because the untracked draft remains there. The root Crowd Entry branch may be deleted only after the root worktree is on `main` and containment is proven.

**Step 5: Report remaining branches**

Run `git branch --no-merged main` and report any non-worktree branches that still contain unique commits. Do not merge or delete those unrelated branches without a separate audit.
