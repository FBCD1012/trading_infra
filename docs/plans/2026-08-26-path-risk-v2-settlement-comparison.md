# Path Risk V2 Merged Settlement Comparison Implementation Plan

> **For Claude:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task.

**Goal:** Show one real-time CLI settlement block per ten-minute window that compares frozen M2 and M3 path quantiles with the realized path.

**Architecture:** Keep the OOS producer and persisted schemas unchanged. Group settled dashboard events by `window_start_ms`, render only groups containing both M2 and M3, and assign one window-level cursor key so the comparison is emitted exactly once.

**Tech Stack:** Python 3 standard library, `unittest`, Rust script integration tests, Bash launcher.

---

### Task 1: Lock the merged settlement behavior with tests

**Files:**
- Modify: `scripts/tests/test_ten_minute_path_risk_v2_dashboard.py`
- Test: `scripts/tests/test_ten_minute_path_risk_v2_dashboard.py`

**Step 1: Write the failing complete-window test**

Create state fixtures containing settled M2 and M3 events for the same window. Assert that the output contains exactly one `[路径结算对比]` block, both frozen phase quantile rows, realized up/down excursion, both coverage labels, and both settlement lags.

**Step 2: Write the failing incomplete-window test**

Create a state fixture containing only settled M2 and assert that no `[路径结算对比]` block is emitted.

**Step 3: Run the tests to verify failure**

Run:

```bash
python3 -m unittest scripts.tests.test_ten_minute_path_risk_v2_dashboard -v
```

Expected: FAIL because the dashboard still emits the old per-phase `[路径覆盖结算 M2]` line.

### Task 2: Implement window-level settlement comparison rendering

**Files:**
- Modify: `scripts/lib/ten_minute_path_risk_v2_dashboard.py`
- Test: `scripts/tests/test_ten_minute_path_risk_v2_dashboard.py`

**Step 1: Add a phase comparison formatter**

Format each phase from its persisted prediction and settlement:

```text
  M2预测 上P50/P80/P95=... | 下=... | 结果=...
```

Reuse `_quantiles` and `_coverage_label` so the numerical formatting and P80 semantics remain unchanged.

**Step 2: Add a merged block formatter**

Format the window header, one M2 row, one M3 row, and a final lag row. Use the realized path from the settled M2 event and preserve the original phase lags.

**Step 3: Group settled events by window**

Continue emitting prediction rows independently. Collect settled events by `prediction.window_start_ms` and phase, then append a comparison record only when both `m2` and `m3` exist.

Use a cursor identity shaped like:

```text
settlement-comparison:<window_start_ms>:<m2_settlement_time_ms>:<m3_settlement_time_ms>
```

**Step 4: Run the focused tests**

Run:

```bash
python3 -m unittest scripts.tests.test_ten_minute_path_risk_v2_dashboard -v
```

Expected: PASS.

**Step 5: Commit the behavior change**

```bash
git add scripts/lib/ten_minute_path_risk_v2_dashboard.py scripts/tests/test_ten_minute_path_risk_v2_dashboard.py
git commit -m "feat(path-risk): compare forecasts at settlement"
```

### Task 3: Verify launcher and workspace integration

**Files:**
- Verify: `scripts/start_path_risk_v2_live_oos.sh`
- Verify: `scripts/start_ten_minute_path_risk_v2_future_oos.sh`
- Test: `tests/start_ten_minute_path_risk_v2_future_oos_script.rs`

**Step 1: Run the launcher-focused integration test**

Run:

```bash
cargo test --test start_ten_minute_path_risk_v2_future_oos_script
```

Expected: PASS with the existing launcher contract unchanged.

**Step 2: Run format and workspace checks**

Run:

```bash
cargo fmt --check
cargo check --workspace --all-targets
```

Expected: PASS.

**Step 3: Run the complete workspace test suite**

Run:

```bash
cargo test --workspace --all-targets
```

Expected: PASS.

**Step 4: Inspect the final diff and repository status**

Confirm that only the dashboard, its tests, and plan documents changed, and that `artifacts/research_streams/` remains untracked and untouched.

### Task 4: Hand off the real-time startup command

**Files:**
- Verify: `scripts/start_path_risk_v2_live_oos.sh`

**Step 1: Stop the existing background instance before foreground display**

Use the existing LaunchAgent label so only the Path Risk supervisor is stopped.

**Step 2: Start the Path Risk-only foreground dashboard**

Run from the refactor worktree:

```bash
bash scripts/start_path_risk_v2_live_oos.sh
```

Expected: real-time window, M2/M3 prediction, merged settlement comparison, and validation progress output; Ctrl-C stops the Path Risk pipeline.
