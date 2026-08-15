# Path-Shape Continuous Settlement Display Implementation Plan

> **For Claude:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task.

**Goal:** Make the standalone Path-Shape terminal emit a continuous ten-minute countdown and exactly one combined path settlement for every terminal window without replaying old history.

**Architecture:** Keep the Rust PathRisk runtime and persisted OOS schemas unchanged. Extend the Python renderer to traverse all runtime events, derive direction-neutral coverage buckets from each frozen prediction and realized path, combine both phases into one terminal line, and persist heartbeat/migration state in the existing cursor JSON.

**Tech Stack:** Python 3 standard library, `unittest`, Bash launcher tests, Rust integration tests.

---

### Task 1: Traverse Every Window And Combine Settlements

**Files:**
- Modify: `scripts/tests/test_ten_minute_path_risk_dashboard.py`
- Modify: `scripts/lib/ten_minute_path_risk_dashboard.py`

**Step 1: Write the failing tests**

Replace the latest-window-only expectation with tests that construct one settled old window plus one active new window and assert:

```python
records = dashboard.lifecycle_events(state)
text = "\n".join(line for _, line in records)
self.assertIn("[路径结果结算]", text)
self.assertIn("120秒 实际上/下=8.00/5.00bps", text)
self.assertIn("覆盖=P80内/P80内", text)
self.assertEqual(text.count("[路径结果结算]"), 1)
```

Add a terminal-window fixture where one phase is `not_evaluable` and assert its reason appears in the same combined line.

**Step 2: Run tests to verify RED**

Run: `python3 scripts/tests/test_ten_minute_path_risk_dashboard.py`

Expected: FAIL because `lifecycle_events` drops old windows and emits per-phase settlement lines.

**Step 3: Implement the minimal renderer change**

In `scripts/lib/ten_minute_path_risk_dashboard.py`:

- iterate `sorted(events, key=window_start_ms)`;
- keep window and prediction keys stable;
- add `_coverage_bucket(actual, quantiles)` returning `P50内`, `P80内`, `P95内`, or `P95外`;
- add `_combined_settlement_line(event)`;
- emit `settlement:{window_id}` only when both phases are settled or not evaluable;
- format not-evaluable phases as `<label>=不可评估(<reason>)`.

**Step 4: Run tests to verify GREEN**

Run: `python3 scripts/tests/test_ten_minute_path_risk_dashboard.py`

Expected: PASS.

**Step 5: Commit**

```bash
git add scripts/lib/ten_minute_path_risk_dashboard.py scripts/tests/test_ten_minute_path_risk_dashboard.py
git commit -m "fix: emit every Path-Shape settlement"
```

### Task 2: Add The Continuous Window Countdown

**Files:**
- Modify: `scripts/tests/test_ten_minute_path_risk_dashboard.py`
- Modify: `scripts/lib/ten_minute_path_risk_dashboard.py`

**Step 1: Write the failing tests**

Add deterministic tests for:

```python
key, line = dashboard.heartbeat_event(state, now_ms=window_start + 530_000)
self.assertIn("[窗口]", line)
self.assertIn("结算倒计时=01:10", line)
self.assertEqual(key, f"heartbeat:{window_id}:{now_ms // 60_000}")
```

Also assert calls in the same minute share a key and calls in the next minute use a new key.

**Step 2: Run tests to verify RED**

Run: `python3 scripts/tests/test_ten_minute_path_risk_dashboard.py`

Expected: FAIL because `heartbeat_event` does not exist.

**Step 3: Implement the minimal heartbeat**

Add `format_countdown` and `heartbeat_event(state, now_ms=None)`. Append its keyed line to the records considered by `main`, allowing the existing cursor to throttle it to once per natural minute.

**Step 4: Run tests to verify GREEN**

Run: `python3 scripts/tests/test_ten_minute_path_risk_dashboard.py`

Expected: PASS.

**Step 5: Commit**

```bash
git add scripts/lib/ten_minute_path_risk_dashboard.py scripts/tests/test_ten_minute_path_risk_dashboard.py
git commit -m "feat: show Path-Shape settlement countdown"
```

### Task 3: Migrate The Cursor Without Historical Output Flood

**Files:**
- Modify: `scripts/tests/test_ten_minute_path_risk_dashboard.py`
- Modify: `scripts/lib/ten_minute_path_risk_dashboard.py`

**Step 1: Write the failing tests**

Add a pure `select_fresh_records(records, cursor, latest_window_id)` test that verifies:

- v1 cursor migration emits no historical lifecycle events and returns all current keys as seen;
- after migration, a newly added settlement key is emitted once;
- an empty cursor for a new runtime emits only the latest window's current lifecycle events.

**Step 2: Run tests to verify RED**

Run: `python3 scripts/tests/test_ten_minute_path_risk_dashboard.py`

Expected: FAIL because cursor migration selection does not exist.

**Step 3: Implement cursor v2**

Add cursor schema `path-risk-dashboard-cursor.v2` and a selection helper. Preserve a maximum of 2,000 seen keys. Update `main` to use the helper, print selected records, and write v2 state atomically.

**Step 4: Run tests to verify GREEN**

Run: `python3 scripts/tests/test_ten_minute_path_risk_dashboard.py`

Expected: PASS.

**Step 5: Commit**

```bash
git add scripts/lib/ten_minute_path_risk_dashboard.py scripts/tests/test_ten_minute_path_risk_dashboard.py
git commit -m "fix: migrate Path-Shape display cursor safely"
```

### Task 4: Verify, Merge, And Observe Live Output

**Files:**
- Verify: `scripts/start_path_shape_oos.sh`
- Verify: `scripts/start_ten_minute_path_risk.sh`
- Verify: `tests/start_services_script.rs`

**Step 1: Run focused display and launcher tests**

Run:

```bash
python3 scripts/tests/test_ten_minute_path_risk_dashboard.py
bash scripts/tests/test_ten_minute_path_risk_launcher.sh
bash scripts/tests/test_start_path_shape_oos.sh
cargo test -q --test start_services_script path_shape_oos_launcher_is_separate_from_directional_models
```

Expected: all PASS.

**Step 2: Run formatting and full regression tests**

Run:

```bash
cargo fmt --check
cargo test -q
git diff --check
```

Expected: all PASS with zero failures.

**Step 3: Merge safely**

Verify the main worktree has no tracked changes, then fast-forward merge `codex/path-risk-l2-variants`. Do not touch existing untracked artifacts or M2/M3 processes.

**Step 4: Verify the live renderer reload**

Observe the existing Path-Shape terminal for one heartbeat and the next completed window. Confirm one `[窗口]` line per minute and one `[路径结果结算]` line per terminal window.

**Step 5: Report**

Report the root cause, settlement coverage counts, exact new output contract, test evidence, and whether a restart was required.

### Task 5: Add P80 Path-Envelope HIT/MISS

**Files:**
- Modify: `scripts/tests/test_ten_minute_path_risk_dashboard.py`
- Modify: `scripts/lib/ten_minute_path_risk_dashboard.py`

**Step 1: Write the failing tests**

Update the combined-settlement expectation to require `120秒=HIT` when both realized excursions are within their predicted P80 values. Add a second fixture whose realized upper excursion exceeds upper P80 and require `120秒=MISS`, while preserving the detailed coverage buckets.

**Step 2: Run tests to verify RED**

Run: `python3 scripts/tests/test_ten_minute_path_risk_dashboard.py`

Expected: FAIL because the current settlement line has coverage buckets but no HIT/MISS verdict.

**Step 3: Implement the minimal verdict**

Add a helper that returns `HIT` only when both realized side excursions are less than or equal to their matching P80 predictions; otherwise return `MISS`. Insert the verdict after each phase label. Do not change inference, settlement data, or unavailable-phase handling.

**Step 4: Verify and merge**

Run the focused Python and launcher tests, then `cargo fmt --check && cargo test -q`. Commit, fast-forward merge, and confirm a real settled window renders the new verdict.
