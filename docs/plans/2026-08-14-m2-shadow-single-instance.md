# M2 Shadow Single-Instance Implementation Plan

> **For Claude:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task.

**Goal:** Prevent duplicate M2/M3 shadow launcher loops and stop permanent restart storms without changing model behavior or historical data.

**Architecture:** Hold a filesystem lock for the full lifetime of `start_ten_minute_m2_shadow.sh`, using the existing PID-aware single-instance helper. Return status 78 when another live owner exists and make the all-strategy supervisor disable only that child for the session on status 78.

**Tech Stack:** Bash process supervision and locking, Rust static script contract tests, shell integration tests.

---

### Task 1: Add a failing launcher single-instance regression test

**Files:**
- Create: `scripts/tests/test_ten_minute_m2_shadow_single_instance.sh`

**Step 1: Build a temporary valid shadow fixture**

Create the identity file, three model files, sample CSV, and a fake executable
that records invocations. Its normal invocation holds until terminated; a separate
test mode exits immediately.

**Step 2: Prove the current launcher is not single-instance**

Run:

```bash
bash scripts/tests/test_ten_minute_m2_shadow_single_instance.sh
```

Expected before implementation: FAIL because a second launcher invokes the fake
binary instead of exiting 78.

### Task 2: Hold a lifetime lock in the shadow launcher

**Files:**
- Modify: `scripts/start_ten_minute_m2_shadow.sh`
- Test: `scripts/tests/test_ten_minute_m2_shadow_single_instance.sh`

**Step 1: Source the existing lock helper and define the lock path**

Use `${M2_SHADOW_RUNTIME_LOCK_DIR:-${OUTPUT_DIR}/m2_shadow_runtime_v1.lock}` and
the expected command `scripts/start_ten_minute_m2_shadow.sh`.

**Step 2: Acquire after validation**

Call `acquire_single_instance_lock`. On status 2, print one owner-exists message
and exit 78. Return other lock errors unchanged as startup failures.

**Step 3: Release on every exit**

Install an EXIT cleanup that stops the active child if needed and calls
`release_single_instance_lock`. Keep INT/TERM behavior interruptible.

**Step 4: Run the focused test**

```bash
bash scripts/tests/test_ten_minute_m2_shadow_single_instance.sh
```

Expected: PASS; second invocation exits 78, never invokes the binary, and a later
invocation succeeds after the first owner exits.

### Task 3: Stop permanent shadow restarts in the unified supervisor

**Files:**
- Modify: `scripts/start_all_strategy_research.sh`
- Modify: `tests/start_services_script.rs`

**Step 1: Add a failing static contract test**

Require `M2_SHADOW_DISABLED`, a guarded health check, and
`research_child_should_restart "$m2_shadow_status"` in the shadow branch.

Run:

```bash
cargo test --test start_services_script all_strategy_launcher_stops_restarting_permanently_disabled_m2_shadow -- --exact
```

Expected before implementation: FAIL because the shadow branch always restarts.

**Step 2: Implement the minimal supervisor change**

Initialize `M2_SHADOW_DISABLED=0`, guard the child check, restart transient errors,
and set the flag plus clear the PID for status 78.

**Step 3: Run focused tests**

```bash
cargo test --test start_services_script all_strategy_launcher_stops_restarting_permanently_disabled_m2_shadow -- --exact
bash scripts/tests/test_ten_minute_m2_shadow_single_instance.sh
```

Expected: both pass.

### Task 4: Verify, integrate, and clean up the runtime

**Files:**
- Verify all changed files.

**Step 1: Run formatting and the full suite**

```bash
cargo fmt --all -- --check
cargo test -q
```

Expected: exit 0.

**Step 2: Commit and fast-forward the active branch**

Commit the tested changes in the isolated worktree and fast-forward
`codex/crowd-entry-v6-2-provisional-calibration` without touching untracked user
artifacts.

**Step 3: Re-resolve and terminate only verified duplicate trees**

Identify command lines for the standalone screen launcher and removed-worktree
launcher immediately before sending TERM. Leave the all-strategy supervisor,
liquidity listener, and unrelated processes running.

**Step 4: Restart the unified shadow child once**

Terminate its current child so the existing supervisor starts the updated launcher
under the lifetime lock.

**Step 5: Verify live state**

Confirm exactly one launcher owner, matching runtime lock PID, healthy liquidity
feeds, advancing state timestamps, and no new lock-collision or missing-binary
messages during a bounded observation window.

