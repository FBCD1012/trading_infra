# M2 Live Lock Recovery and Freshness Implementation Plan

> **For Claude:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task.

**Goal:** Make M2 live-shadow recover automatically from abandoned locks and prevent stale historical input from being displayed as live.

**Architecture:** Reuse the infrastructure-owned PID-aware lock in the M2 research lifecycle. Keep the persisted state schema unchanged and strengthen the M4 renderer's derived health check with the latest source event boundary.

**Tech Stack:** Rust, Python 3 unittest, Cargo workspace tests.

---

### Task 1: Recover abandoned M2 live locks

**Files:**
- Modify: `tests/ten_minute_m2_live_shadow.rs`
- Modify: `crates/trading-research/src/ten_minute_m2/live_shadow.rs`

**Step 1: Write the failing test**

Add a test that initializes an M2 OOS fixture, creates a zero-byte `m2_live_shadow_state_v1.lock`, and calls `update_m2_live_shadow_at`. Assert that the update succeeds and the lock is removed on return.

**Step 2: Run test to verify it fails**

Run: `cargo test --test ten_minute_m2_live_shadow abandoned_live_lock_is_recovered -- --exact`

Expected: FAIL with `M2 live shadow update is already running`.

**Step 3: Write minimal implementation**

Replace `ExclusiveSentinelLock` with `RecoverablePidLock` for the M2 live update lock.

**Step 4: Run focused tests**

Run: `cargo test --test ten_minute_m2_live_shadow`

Expected: PASS.

### Task 2: Reject false-live historical source state

**Files:**
- Modify: `tests/test_ten_minute_m4_dashboard.py`
- Modify: `scripts/lib/ten_minute_m4_dashboard.py`

**Step 1: Write the failing test**

Add a dashboard test with a fresh `updated_at_ms` but only an event whose `target_settlement_ms` is already in the past. Assert `live_shadow=STALE` and `上游已停更`.

**Step 2: Run test to verify it fails**

Run: `python3 -m unittest tests/test_ten_minute_m4_dashboard.py`

Expected: FAIL because the current renderer reports `RUNNING`.

**Step 3: Write minimal implementation**

Derive the latest source event target and require it not to be older than `now_ms` in addition to the existing heartbeat-age check.

**Step 4: Run focused tests**

Run: `python3 -m unittest tests/test_ten_minute_m4_dashboard.py`

Expected: PASS.

### Task 3: Regression verification

**Files:**
- No production changes.

**Step 1: Format**

Run: `cargo fmt --check`

Expected: PASS.

**Step 2: Run workspace tests**

Run: `cargo test --workspace --all-targets`

Expected: PASS.

**Step 3: Run launcher tests**

Run: `bash scripts/tests/test_ten_minute_m2_future_oos_launcher.sh && bash scripts/tests/test_ten_minute_m4_future_oos_launcher.sh`

Expected: PASS.

**Step 4: Commit**

Commit the implementation with a focused bug-fix message.
