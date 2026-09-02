# Path Structure One-Click Live Implementation Plan

> **For Claude:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task.

**Goal:** Add one command that owns the minimal Liquidity, Path Risk, and Path Structure lifecycle.

**Architecture:** A Bash coordinator composes the two supported single-purpose launchers and reuses the shared bounded process-tree shutdown library. It waits for explicit upstream readiness before launching the collector and never starts unrelated models or strategies.

**Tech Stack:** Bash 3.2, curl, existing Rust release binaries, shell integration tests.

---

### Task 1: Lock the launcher contract

**Files:**
- Create: `scripts/tests/test_start_ten_minute_path_structure_live.sh`

1. Write a failing test that requires the new launcher, its three-stage lifecycle, forbidden-entry checks, and shell syntax validity.
2. Run `bash scripts/tests/test_start_ten_minute_path_structure_live.sh` and verify it fails because the launcher is absent.

### Task 2: Implement the coordinator

**Files:**
- Create: `scripts/start_ten_minute_path_structure_live.sh`

1. Parse the minimal runtime/config/binary/output and timeout options.
2. Start `start_path_risk_v2_raw_oos.sh` in the background.
3. Wait until Liquidity health is usable and Path Risk state exists.
4. Start `start_ten_minute_path_structure_oos.sh` in the foreground/background lifecycle.
5. Reuse `process_tree.sh` to stop and reap both process trees on failure or signal.
6. Run the new test and verify it passes.

### Task 3: Verify and document usage

**Files:**
- Modify: `README.md`

1. Add the one-command research-only invocation and explain its owned components.
2. Run the new launcher test, existing Path Structure launcher test, `bash -n`, focused Rust tests, and `cargo fmt --check`.
3. Commit the implementation independently.
