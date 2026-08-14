# Ten-Minute Compact Event Display Implementation Plan

> **For Claude:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task.

**Goal:** Replace repeated verbose terminal blocks with a compact heartbeat and one-time window, prediction-start, prediction-complete, and settlement announcements containing a 2-of-3 majority conclusion.

**Architecture:** Keep model and settlement state unchanged. Extend the existing pure-Python renderer with compact snapshot and keyed-event modes, then make the Bash launcher seed and deduplicate those semantic event keys while printing only a low-frequency two-line heartbeat.

**Tech Stack:** Python 3 standard library, Bash 3-compatible shell, Rust contract tests, `unittest`.

---

### Task 1: Compact Snapshot And Majority Formatting

**Files:**
- Modify: `scripts/lib/ten_minute_m2_dashboard.py`
- Modify: `tests/test_ten_minute_m2_dashboard.py`

**Step 1: Write the failing compact-output tests**

Add tests that call a new `render_compact_status` function and assert:

```python
rendered = dashboard.render_compact_status(live_state(settled=False), 1_160_000)
self.assertIn("[窗口] 08:16:40→08:26:40", rendered)
self.assertIn("[状态]", rendered)
self.assertNotIn("OOS", rendered)
self.assertNotIn("snapshot_age", rendered)
self.assertNotIn("LogLoss", rendered)
```

Add table-driven assertions for a new `format_prediction_summary` helper:

```python
self.assertEqual(summary.majority, "UP 2:1")
self.assertEqual(tied.majority, "分歧 1:1")
self.assertEqual(waiting.parts[-1], "M3=WAIT")
```

**Step 2: Run the tests to verify they fail**

Run: `python3 tests/test_ten_minute_m2_dashboard.py -v`

Expected: FAIL because the compact helpers do not exist.

**Step 3: Implement minimal compact helpers**

Add a small immutable summary value and pure helpers that:

- select the latest window;
- format only the window/countdown and health/safety lines;
- format each frozen candidate as `NAME=UP|DOWN NN.N%`;
- format waiting and not-evaluable candidates explicitly;
- count only frozen non-neutral votes;
- return `UP x:y`, `DOWN x:y`, `分歧 x:y`, or `无结论`.

Do not read or change the OOS report in compact status mode.

**Step 4: Run the tests to verify they pass**

Run: `python3 tests/test_ten_minute_m2_dashboard.py -v`

Expected: all dashboard tests PASS.

**Step 5: Commit**

```bash
git add scripts/lib/ten_minute_m2_dashboard.py tests/test_ten_minute_m2_dashboard.py
git commit -m "feat: format compact three-model status"
```

### Task 2: Stable Lifecycle Event Records

**Files:**
- Modify: `scripts/lib/ten_minute_m2_dashboard.py`
- Modify: `tests/test_ten_minute_m2_dashboard.py`

**Step 1: Write failing lifecycle-event tests**

Create fixtures for a new window, partial predictions, complete predictions,
not-evaluable completion, and settlement. Assert `lifecycle_events(state)`
returns ordered `(key, line)` records such as:

```python
("window:live-event:1000000", "[窗口开始] 08:16:40→08:26:40 | M2出数=08:18:40 | M3出数=08:19:40")
("prediction-start:live-event:...", "[预测开始] ... | 多数=UP 2:0")
("prediction-complete:live-event:...", "[预测完成] ... | 多数=UP 2:1")
("settlement:live-event:1601289", "[结果结算] 实际=UP | ... | lag=1289ms")
```

Assert unrelated `updated_at_ms` and report changes do not change event keys.

**Step 2: Run the tests to verify they fail**

Run: `python3 tests/test_ten_minute_m2_dashboard.py -v`

Expected: FAIL because keyed lifecycle records are not implemented.

**Step 3: Implement event derivation and CLI modes**

Implement `lifecycle_events(state)` from frozen event/candidate/settlement
identity only. Add CLI `--mode` choices:

- `status`: compact current snapshot;
- `events`: tab-separated `key<TAB>human line` records;
- `full`: the existing detailed diagnostic renderer for manual inspection.

Default to `status`. Keep the detailed renderer callable but remove it from the
primary launcher path.

**Step 4: Verify tests and real-state rendering**

Run:

```bash
python3 tests/test_ten_minute_m2_dashboard.py -v
python3 scripts/lib/ten_minute_m2_dashboard.py --mode status \
  --state logs/ten_minute_m2_future_oos_v2/m2_live_shadow_state_v1.json \
  --report logs/ten_minute_m2_future_oos_v2/m2_future_oos_report_v2.json
python3 scripts/lib/ten_minute_m2_dashboard.py --mode events \
  --state logs/ten_minute_m2_future_oos_v2/m2_live_shadow_state_v1.json \
  --report logs/ten_minute_m2_future_oos_v2/m2_future_oos_report_v2.json
```

Expected: tests PASS; status is at most two routine lines; events contain stable
keys and the human prediction/settlement conclusions.

**Step 5: Commit**

```bash
git add scripts/lib/ten_minute_m2_dashboard.py tests/test_ten_minute_m2_dashboard.py
git commit -m "feat: emit keyed model lifecycle announcements"
```

### Task 3: Launcher Deduplication And Noise Removal

**Files:**
- Modify: `scripts/start_ten_minute_pricing_display.sh`
- Modify: `tests/start_services_script.rs`

**Step 1: Write failing launcher-contract tests**

Replace the verbose-display contract with assertions that the launcher:

```rust
assert!(script.contains("--mode status"));
assert!(script.contains("--mode events"));
assert!(script.contains("SEEN_M2_EVENT_KEYS"));
assert!(script.contains("prediction-start:"));
assert!(!primary_loop.contains("研究EV多="));
assert!(!primary_loop.contains("[OOS"));
```

Also require the default heartbeat to be at least 60 seconds and retain
`RESEARCH ONLY`, signal cleanup, and one-command background supervision.

**Step 2: Run the focused test to verify it fails**

Run: `cargo test --test start_services_script ten_minute_display -- --nocapture`

Expected: FAIL because the launcher still renders the verbose Python block.

**Step 3: Implement the minimal Bash event loop**

Remove the embedded verbose ten-minute Python renderer from the foreground
path. On the first successful read:

- print one compact `--mode status` snapshot;
- read `--mode events` records and seed `SEEN_M2_EVENT_KEYS` without replaying
  historical events.

On subsequent state signature changes:

- print only unseen keyed event lines;
- add each key to the session-local seen set.

Every 60 seconds print the two-line compact status heartbeat. Deduplicate
renderer failures so one persistent failure does not flood the terminal.
Continue writing all background details to `RESEARCH_LOG`.

**Step 4: Verify focused behavior**

Run:

```bash
bash -n scripts/start_ten_minute_pricing_display.sh
cargo test --test start_services_script ten_minute_display -- --nocapture
python3 tests/test_ten_minute_m2_dashboard.py -v
```

Expected: syntax and all focused tests PASS.

**Step 5: Commit**

```bash
git add scripts/start_ten_minute_pricing_display.sh tests/start_services_script.rs
git commit -m "feat: announce model lifecycle without terminal noise"
```

### Task 4: Regression And Live Smoke Verification

**Files:**
- Modify: `docs/plans/2026-08-14-ten-minute-compact-event-display-design.md`

**Step 1: Run formatting and focused verification**

Run:

```bash
cargo fmt --all -- --check
python3 tests/test_ten_minute_m2_dashboard.py -v
cargo test --test ten_minute_m2_live_shadow --test start_services_script
bash -n scripts/start_ten_minute_pricing_display.sh \
  scripts/start_ten_minute_m2_shadow.sh \
  scripts/start_all_strategy_research.sh
```

Expected: all commands PASS.

**Step 2: Run the complete regression suite**

Run: `cargo test`

Expected: all non-ignored tests PASS.

**Step 3: Smoke-test production state without restarting model logic**

Render `--mode status` twice and `--mode events` twice against the live output.
Confirm status stays compact, semantic keys remain byte-identical, and current
probabilities/settlements match the persisted state. Then run the public
launcher briefly in a TTY and confirm repeated five-second state updates do not
repeat event announcements.

**Step 4: Record verification evidence**

Append the exact commands and observed one-time event behavior to the design
document. State explicitly that strategy and settlement behavior did not
change.

**Step 5: Commit**

```bash
git add docs/plans/2026-08-14-ten-minute-compact-event-display-design.md
git commit -m "docs: verify compact model event display"
```
