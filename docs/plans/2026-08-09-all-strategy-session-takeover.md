# All-Strategy Session Takeover Implementation Plan

> **For Claude:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task.

**Goal:** Make repeated execution of the all-strategy startup command safely replace the existing project-owned session instead of failing on the live single-instance lock.

**Architecture:** Extend the single-instance helper with verified owner lookup and a takeover guard. The outer all-strategy script stops the old root session before acquiring the primary lock; the inner cleanup uses the existing bounded process-tree shutdown only for verified orphan project binaries.

**Tech Stack:** macOS Bash 3.2, `ps`, `lsof`, existing process-tree helpers, isolated shell integration tests.

---

### Task 1: Verified lock-owner takeover helper

**Files:**
- Modify: `scripts/lib/single_instance.sh`
- Create: `scripts/tests/test_single_instance_takeover.sh`

**Steps:**
1. Write failing shell tests using temporary lock directories and controlled child processes for verified owner shutdown, mismatched-command refusal, stale-lock recovery and takeover-lock exclusion.
2. Run `bash scripts/tests/test_single_instance_takeover.sh` and verify the new takeover cases fail for the missing helper.
3. Implement owner inspection and takeover guard functions without changing existing lock acquisition semantics.
4. Re-run the focused shell tests and verify they pass.

### Task 2: Default replacement in the all-strategy launcher

**Files:**
- Modify: `scripts/start_all_strategy_research.sh`
- Create: `scripts/tests/test_start_all_strategy_takeover.sh`

**Steps:**
1. Write a failing integration test with an isolated lock path and a controlled old root process proving a second launcher stops the old owner before continuing.
2. Run the focused test and confirm current behavior exits with the live-lock message.
3. Add default takeover before primary lock acquisition, bounded graceful wait, verified forced cleanup and concise status output.
4. Re-run the focused integration test and `bash -n scripts/start_all_strategy_research.sh`.

### Task 3: Bounded orphan binary cleanup

**Files:**
- Modify: `scripts/start_clean_research.sh`
- Create or modify: `scripts/tests/test_start_clean_research_cleanup.sh`

**Steps:**
1. Write a failing test proving a verified project-owned child that ignores `TERM` is force-cleaned after the configured grace period.
2. Run the focused test and confirm the old five-second failure path is reproduced.
3. Replace the single-PID polling implementation with the shared bounded process-tree cleanup while preserving command and working-directory validation.
4. Re-run focused tests and syntax checks.

### Task 4: Full verification and live takeover

**Files:**
- Modify only if verification exposes a defect.

**Steps:**
1. Run all new shell tests.
2. Run `bash -n` on every modified script.
3. Run `cargo test --quiet` because startup contracts are consumed by Rust process tests.
4. Execute `bash scripts/start_all_strategy_research.sh --config config.yaml` while the current complete session is alive.
5. Verify the old root PID exits, the lock records the new root PID, only one listener owns port 8787, and the health endpoint is ready.
