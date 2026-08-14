# M0 And Calibration Worktree Integration Implementation Plan

> **For Claude:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task.

**Goal:** Consolidate the tested M0 research pipeline and fractional-timestamp calibration fix into the active branch without regressing current M2/M3 runtime behavior or losing worktree artifacts.

**Architecture:** Use a dedicated integration branch based on the current active branch. Commit the calibration fix separately, merge the complete M0 branch with both-side conflict resolution, validate the combined tree, preserve unique untracked artifacts, then merge and clean only verified worktrees.

**Tech Stack:** Rust, Cargo integration tests, Bash launchers, Git worktrees and merge history.

---

### Task 1: Preserve the calibration timestamp fix

**Files:**
- Modify: `src/research/crowd_entry_joint_path/dataset.rs`
- Modify: `tests/crowd_entry_joint_path_dataset.rs`

**Step 1: Verify the existing focused regression**

Run in `crowd-entry-v6-2-calibration-run`:

```bash
cargo test --test crowd_entry_joint_path_dataset compact_fractional_markout_timestamp_is_accepted -- --exact
```

Expected: PASS.

**Step 2: Commit the two-file fix**

Commit only the parser and its regression test. Do not add generated artifacts.

**Step 3: Integrate the commit**

Cherry-pick the single calibration commit into `m0-calibration-integration` and
rerun the focused test.

### Task 2: Merge the M0 branch and resolve registrations

**Files:**
- Merge: `codex/ten-minute-m0-probability`
- Resolve: `src/main.rs`
- Resolve: `src/main/cli.rs`
- Resolve: `src/main/dispatch.rs`
- Resolve: `src/main/tests.rs`
- Resolve: `src/research/mod.rs`
- Verify: `tests/start_services_script.rs`

**Step 1: Merge without discarding either side**

Run:

```bash
git merge --no-ff codex/ten-minute-m0-probability
```

Expected: conflicts only in the predicted registration files.

**Step 2: Resolve each conflict**

Keep every current command, enum variant, dispatch arm, module registration, and
test. Add M0 probability, dataset, validation, Lead5m, compact-depth, and future
OOS registrations alongside them. Do not select an entire side wholesale.

**Step 3: Check conflict and syntax state**

Run:

```bash
rg -n '^(<<<<<<<|=======|>>>>>>>)' src tests scripts
cargo fmt --all -- --check
```

Expected: no conflict markers and formatting clean after `cargo fmt --all` if
needed.

**Step 4: Commit the merge**

Record the branch integration as one merge commit after focused tests compile.

### Task 3: Verify the combined research and runtime surface

**Files:**
- Test existing M0, M2/M3, crowd-entry, startup, and runtime modules.

**Step 1: Run focused suites**

```bash
cargo test --test crowd_entry_joint_path_dataset
cargo test --test ten_minute_m0_features
cargo test --test ten_minute_m0_dataset
cargo test --test ten_minute_m0_dataset_builder
cargo test --test ten_minute_m0_inference
cargo test --test ten_minute_m0_training
cargo test --test ten_minute_m0_validation
cargo test --test ten_minute_m0_lead5m
cargo test --test ten_minute_m0_lead5m_oos
cargo test --test ten_minute_m2_live_shadow
cargo test --test start_services_script
bash scripts/tests/test_ten_minute_m2_shadow_single_instance.sh
```

Expected: all pass.

**Step 2: Run full verification**

```bash
cargo fmt --all -- --check
cargo test -q
```

Expected: exit 0 with no failures.

### Task 4: Preserve artifacts and consolidate worktrees

**Files:**
- Preserve: `artifacts/risk_reports/*`
- Preserve: `artifacts/research_streams/*`

**Step 1: Copy only missing identity reports**

Copy the four missing risk reports without replacing existing report names and
verify SHA-256 equality between source and destination.

**Step 2: Archive M0 research-stream evidence**

Preserve the compact-depth gzip/manifest and failed staging evidence without
promoting failed staging files into the active stream. Verify gzip readability
and archive contents.

**Step 3: Merge into the active branch**

Merge `codex/m0-calibration-integration` into
`codex/crowd-entry-v6-2-provisional-calibration`, preserving current untracked
artifacts.

**Step 4: Re-run final verification**

Run formatting, shadow single-instance regression, and the full Rust suite on the
merged active branch.

**Step 5: Clean verified worktrees**

Remove clean, fully merged worktrees and their merged branches. Remove dirty
source worktrees only after their artifacts are preserved and their tracked state
is clean. Never force-delete a branch with unique unmerged commits.
