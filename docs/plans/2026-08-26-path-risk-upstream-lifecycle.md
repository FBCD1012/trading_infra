# Path Risk V2 Upstream Lifecycle Recovery Implementation Plan

> **For Claude:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task.

**Goal:** Prevent Path Risk Future OOS from empty-polling after its Liquidity feature producer exits.

**Architecture:** Keep startup-time Liquidity reuse, then supervise both the OOS child and the health endpoint from the top-level launcher. After consecutive health failures, start an owned minimal Liquidity producer; if recovery fails, terminate OOS and exit non-zero.

**Tech Stack:** Bash 3.2, Rust integration tests, existing process-tree helpers.

---

### Task 1: Reproduce the reuse-to-death race

**Files:**
- Modify: `tests/start_ten_minute_path_risk_v2_future_oos_script.rs`

1. Add an integration fixture whose health probe succeeds at startup, then fails until the fake minimal Liquidity producer starts.
2. Launch `start_path_risk_v2_live_oos.sh` and assert that the fake producer marker appears.
3. Run the focused test and verify it fails because the current launcher waits only for OOS and never recovers Liquidity.

### Task 2: Add continuous upstream supervision

**Files:**
- Modify: `scripts/start_path_risk_v2_live_oos.sh`

1. Extract minimal-producer startup/readiness into a function.
2. After launching OOS, poll OOS liveness and Liquidity health.
3. After consecutive failures, attempt one owned-producer recovery with explicit status output.
4. If recovery fails, exit non-zero so cleanup terminates OOS; if it succeeds, continue supervision.
5. Run the focused test and verify it passes.

### Task 3: Verify and commit

**Files:**
- Test: `tests/start_ten_minute_path_risk_v2_future_oos_script.rs`
- Test: `scripts/start_path_risk_v2_live_oos.sh`

1. Run `bash -n scripts/start_path_risk_v2_live_oos.sh scripts/start_ten_minute_path_risk_v2_future_oos.sh`.
2. Run the focused Rust integration test.
3. Run `cargo fmt --check` and the relevant script/architecture tests.
4. Review the diff to ensure model behavior and schemas did not change.
5. Commit the implementation separately from the design.
