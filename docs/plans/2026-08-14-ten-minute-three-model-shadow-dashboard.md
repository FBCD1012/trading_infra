# Ten-Minute Three-Model Shadow Dashboard Implementation Plan

> **For Claude:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task.

**Goal:** Add a one-click, research-only terminal dashboard that shows M2-Z, M2-Z+momentum, and M3-distance predictions from event start through fixed-boundary settlement and cumulative future-OOS results.

**Architecture:** First integrate the already-frozen M2/M3 research branch into the active source tree. Add a Rust live-shadow lifecycle engine that scores immutable M2/M3 as-of observations, reconciles them with the existing fixed-boundary markout, and persists compact atomic state plus append-only events. Run that engine beside the existing future-OOS supervisor and render its state/report through a small Python formatter inside the existing single-writer ten-minute terminal.

**Tech Stack:** Rust 2024, Clap, Serde/serde_json, CSV-compatible append files, Bash supervisors, Python 3 standard library, Cargo integration tests, Python unittest.

---

### Task 1: Integrate the frozen M2/M3 research pipeline

**Files:**
- Merge from branch: `codex/ten-minute-m2-probability`
- Verify: `src/research/ten_minute_m2/*.rs`
- Verify: `src/main/cli.rs`
- Verify: `src/main/dispatch.rs`
- Verify: `scripts/start_ten_minute_m2_future_oos.sh`
- Verify: `tests/ten_minute_m2_*.rs`

**Step 1: Confirm both branches are based on the expected common commit**

Run:

```bash
git merge-base HEAD codex/ten-minute-m2-probability
git status --short --branch
```

Expected: merge base `06f9646e91a211e0c1190524c5744bcf0ef17a04`; only the user's pre-existing untracked artifacts are present.

**Step 2: Merge the reviewed research branch**

Run:

```bash
git merge --no-ff codex/ten-minute-m2-probability -m "feat: integrate frozen M2 research pipeline"
```

Expected: M2 dataset, model, training, artifact, future-OOS, CLI, tests, and supervisor files enter the active branch without introducing any `.worktrees` runtime path.

**Step 3: Run the imported focused tests**

Run:

```bash
cargo test --test ten_minute_m2_dataset --test ten_minute_m2_model --test ten_minute_m2_training --test ten_minute_m2_artifact --test ten_minute_m2_future_oos --test ten_minute_m2_cli
```

Expected: all imported tests pass.

**Step 4: Prove execution surfaces are still isolated**

Run:

```bash
rg -n "ten_minute_m2" src/alpha src/paper.rs src/live.rs src/strategy.rs
```

Expected: no M2/M3 registration in Alpha, Paper, Live, or strategy execution code.

### Task 2: Define and test the live prediction lifecycle

**Files:**
- Create: `src/research/ten_minute_m2/live_shadow.rs`
- Modify: `src/research/ten_minute_m2/mod.rs`
- Create: `tests/ten_minute_m2_live_shadow.rs`

**Step 1: Write failing lifecycle tests**

Add fixture-driven tests for:

```rust
#[test]
fn live_event_waits_then_freezes_m2_and_m3_predictions() {
    let mut state = fixture_state_at_window_start();
    update_live_state(&mut state, 119_999, &[], &models()).unwrap();
    assert_eq!(state.models["m2_z_only.v2"].status, WaitingForObservation);

    update_live_state(&mut state, 120_000, &[m2_snapshot()], &models()).unwrap();
    let original = state.models["m2_z_only.v2"].prediction.clone().unwrap();
    update_live_state(&mut state, 179_999, &[newer_snapshot()], &models()).unwrap();
    assert_eq!(state.models["m2_z_only.v2"].prediction.as_ref(), Some(&original));

    update_live_state(&mut state, 180_000, &[m3_snapshot()], &models()).unwrap();
    assert!(state.models["m3_distance_shadow.v2"].prediction.is_some());
    assert!(!state.actionable);
}
```

Also test `WAITING_FOR_WINDOW`, `PENDING_SETTLEMENT`, `NOT_EVALUABLE`, neutral probability, missing momentum, stale snapshot, and model/protocol mismatch.

**Step 2: Run the test to verify it fails**

Run:

```bash
cargo test --test ten_minute_m2_live_shadow
```

Expected: fail because `live_shadow` and its types do not exist.

**Step 3: Implement the minimal lifecycle domain**

Define:

```rust
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum M2LiveLifecycle {
    WaitingForWindow,
    WaitingForObservation,
    Predicted,
    PendingSettlement,
    Settled,
    NotEvaluable,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct M2LivePrediction {
    pub candidate: M2Candidate,
    pub model_version: String,
    pub scheduled_observation_ms: i64,
    pub predicted_at_ms: i64,
    pub snapshot_time_ms: i64,
    pub snapshot_age_ms: i64,
    pub up_probability: f64,
    pub down_probability: f64,
    pub feature_values: Vec<f64>,
    pub actionable: bool,
}
```

Add event, anchor, snapshot, per-candidate lifecycle, and live-state structs. Reuse `predict_m2_probability`; expose phase elapsed/remaining helpers from `dataset.rs` instead of duplicating 120/180-second constants.

The update rule must select only the newest causal snapshot at or before the scheduled phase, require age `<= 2_000ms`, require high confidence and execution grade, and never overwrite an existing prediction.

**Step 4: Run the test to verify it passes**

Run:

```bash
cargo test --test ten_minute_m2_live_shadow
```

Expected: all lifecycle tests pass.

**Step 5: Commit**

```bash
git add src/research/ten_minute_m2/live_shadow.rs src/research/ten_minute_m2/mod.rs src/research/ten_minute_m2/dataset.rs tests/ten_minute_m2_live_shadow.rs
git commit -m "feat: model M2 live shadow lifecycle"
```

### Task 3: Load causal start data and reconcile fixed-boundary settlement

**Files:**
- Modify: `src/research/ten_minute_m2/live_shadow.rs`
- Modify: `tests/ten_minute_m2_live_shadow.rs`

**Step 1: Write failing source and settlement tests**

Create temporary CSV fixtures with the production headers from:

- `logs/ten_minute_pricing_samples_v4.csv` for the M0 anchor;
- `logs/microstructure_state_samples_v4.csv` for phase snapshots;
- `logs/ten_minute_pricing_markouts_v4.csv` for settlement.

Assert that the loader records:

```rust
assert_eq!(event.window_start_ms, 1_000_000);
assert_eq!(event.target_settlement_ms, 1_600_000);
assert_eq!(event.strike_price, 100_000.0);
assert_eq!(event.m0_remaining_volatility_bps, 20.0);
assert_eq!(event.settlement.as_ref().unwrap().settlement_price_source, "AggTradeLast");
assert_eq!(event.models["m2_z_only.v2"].result, Some(M2LiveResult::Hit));
assert!((event.models["m2_z_only.v2"].brier.unwrap() - 0.04).abs() < 1e-12);
```

Add cases for a M0 sample later than 10 seconds, a mismatched target, a pre-boundary price, `FLAT`, missing settlement, and lag above 5,000 milliseconds.

**Step 2: Run the test to verify it fails**

Run:

```bash
cargo test --test ten_minute_m2_live_shadow source settlement
```

Expected: fail because CSV source/reconciliation functions are missing.

**Step 3: Implement causal loaders and settlement**

Add functions equivalent to:

```rust
pub fn load_latest_live_anchor(samples_path: &Path, now_ms: i64) -> anyhow::Result<Option<M2LiveAnchor>>;
pub fn load_live_snapshots(path: &Path, window_start_ms: i64) -> anyhow::Result<Vec<M2LiveSnapshot>>;
pub fn reconcile_live_settlement(markouts_path: &Path, event: &mut M2LiveEvent) -> anyhow::Result<()>;
```

The start anchor comes from the earliest eligible ten-minute pricing sample for the event and reads `window_start_time`, `target_settlement_time`, `strike_price`, and M0 `remaining_volatility_bps`. Settlement must use the matching event's existing markout row with `settlement_price_source=AggTradeLast`, `timely=true`, and `0<=lag_ms<=5000`.

Map outcome `WIN` to UP, `LOSS` to DOWN, and preserve `FLAT` as non-evaluable for the binary Brier calculation. Compute signed USDT change, basis-point change, research lean, hit/miss/neutral, and per-event Brier without any payout or execution logic.

**Step 4: Run the test to verify it passes**

Run:

```bash
cargo test --test ten_minute_m2_live_shadow
```

Expected: source, causality, and settlement tests pass.

**Step 5: Commit**

```bash
git add src/research/ten_minute_m2/live_shadow.rs tests/ten_minute_m2_live_shadow.rs
git commit -m "feat: reconcile M2 shadow predictions"
```

### Task 4: Persist live state and expose shadow CLI commands

**Files:**
- Modify: `src/research/ten_minute_m2/live_shadow.rs`
- Modify: `src/research/ten_minute_m2/mod.rs`
- Modify: `src/main/cli.rs`
- Modify: `src/main/dispatch.rs`
- Modify: `src/main.rs`
- Modify: `src/main/tests.rs`
- Modify: `tests/ten_minute_m2_live_shadow.rs`
- Modify: `tests/ten_minute_m2_cli.rs`

**Step 1: Write failing persistence and CLI tests**

Test these commands:

```text
trading_system ten-minute-m2 shadow update \
  --output-dir logs/ten_minute_m2_future_oos_v2 \
  --samples logs/ten_minute_pricing_samples_v4.csv

trading_system ten-minute-m2 shadow status \
  --output-dir logs/ten_minute_m2_future_oos_v2
```

Assert the update creates `m2_live_shadow_state_v1.json` atomically, appends a single header plus one immutable lifecycle row per candidate/event, survives restart without duplicate predictions, uses its own lock, and retains `actionable=false`.

**Step 2: Run tests to verify they fail**

Run:

```bash
cargo test --test ten_minute_m2_live_shadow --test ten_minute_m2_cli
```

Expected: fail because the shadow subcommands and persistence API are absent.

**Step 3: Implement persistence and CLI dispatch**

Add `TenMinuteM2ShadowCommand::{Update,Status}` beneath `TenMinuteM2Command::Shadow`. `update` loads the frozen future-OOS identity and copied models from the output directory, uses identity-bound microstructure/markout paths plus the explicit samples path, updates live state, then prints compact research-only status. `status` is strictly read-only.

Use constants:

```rust
pub const M2_LIVE_STATE_FILE: &str = "m2_live_shadow_state_v1.json";
pub const M2_LIVE_EVENTS_FILE: &str = "m2_live_shadow_events_v1.csv";
const M2_LIVE_LOCK_FILE: &str = "m2_live_shadow_state_v1.lock";
```

**Step 4: Run tests to verify they pass**

Run:

```bash
cargo test --test ten_minute_m2_live_shadow --test ten_minute_m2_cli
```

Expected: persistence, identity, idempotency, and CLI tests pass.

**Step 5: Commit**

```bash
git add src/research/ten_minute_m2/live_shadow.rs src/research/ten_minute_m2/mod.rs src/main/cli.rs src/main/dispatch.rs src/main.rs src/main/tests.rs tests/ten_minute_m2_live_shadow.rs tests/ten_minute_m2_cli.rs
git commit -m "feat: expose M2 live shadow state"
```

### Task 5: Supervise live shadow scoring in the one-click research runtime

**Files:**
- Create: `scripts/start_ten_minute_m2_shadow.sh`
- Modify: `scripts/start_all_strategy_research.sh`
- Modify: `tests/start_services_script.rs`

**Step 1: Write failing launcher contract tests**

Assert that the new launcher:

- validates a prebuilt `TRADING_SYSTEM_BIN_PATH`;
- validates output directory, future identity, models, and sample source;
- runs `ten-minute-m2 shadow update` every five seconds;
- does not compile or retrain in its loop;
- contains no `.worktrees` path;
- forwards one INT/TERM and exits cleanly.

Assert `start_all_strategy_research.sh` tracks, stops, reaps, and restarts the shadow child without allowing its failure to kill Alpha or pricing collection.

**Step 2: Run the launcher test to verify it fails**

Run:

```bash
cargo test --test start_services_script ten_minute_m2_shadow
```

Expected: fail because the launcher is absent and the all-strategy runtime does not start it.

**Step 3: Implement the supervisor**

Create a fail-closed loop using the shared release binary and environment defaults:

```bash
M2_OUTPUT_DIR="${M2_OUTPUT_DIR:-logs/ten_minute_m2_future_oos_v2}"
M2_SAMPLES_PATH="${M2_SAMPLES_PATH:-logs/ten_minute_pricing_samples_v4.csv}"
M2_SHADOW_INTERVAL_SEC="${M2_SHADOW_INTERVAL_SEC:-5}"
```

Integrate its PID into the existing process-tree cleanup and health loop. If the M2 artifacts are not initialized, emit a concise research warning and keep the main runtime alive; never substitute another model or train automatically.

**Step 4: Verify syntax and tests**

Run:

```bash
bash -n scripts/start_ten_minute_m2_shadow.sh
bash -n scripts/start_all_strategy_research.sh
cargo test --test start_services_script ten_minute_m2_shadow
```

Expected: shell syntax and focused launcher tests pass.

**Step 5: Commit**

```bash
git add scripts/start_ten_minute_m2_shadow.sh scripts/start_all_strategy_research.sh tests/start_services_script.rs
git commit -m "feat: supervise M2 live shadow scoring"
```

### Task 6: Render prediction start, pending state, and settlement result

**Files:**
- Create: `scripts/lib/ten_minute_m2_dashboard.py`
- Create: `tests/test_ten_minute_m2_dashboard.py`

**Step 1: Write failing formatter tests**

Use JSON fixtures for waiting, partial M2-only prediction, all-three pending, settled, late settlement, stale input, and missing report. Assert stable text such as:

```text
[三模型] RESEARCH ONLY · NO TRADE · actionable=false
[窗口] ID=... · 开始=08:20:00 · 结算=08:30:00 · 剩余=06:41
[模型1 M2-Z] P(UP)=0.6210 · P(DOWN)=0.3790 · 倾向=UP · 出数=08:22:00.412 · snapshot_age=412ms
[模型3 M3距离] WAIT · 预计出数=08:23:00 · 倒计时=00:19
[结算] 开盘=... · 结算=... · 实际=UP · lag=1289ms · source=AggTradeLast
[结果] M2-Z=HIT/Brier=0.143641 · M2-Z+动量=MISS/... · M3距离=HIT/...
```

**Step 2: Run tests to verify they fail**

Run:

```bash
python3 -m unittest tests.test_ten_minute_m2_dashboard -v
```

Expected: fail because the formatter module is absent.

**Step 3: Implement a pure standard-library formatter**

Provide pure functions `read_json`, `format_local_time`, `format_countdown`, `format_model_row`, `format_settlement`, `format_oos_metrics`, and `render_dashboard`. Accept `--state`, `--report`, and optional `--now-ms`; print concise Chinese terminal lines. Never print trade size, PnL, expectancy, or an execution verb.

**Step 4: Run tests to verify they pass**

Run:

```bash
python3 -m unittest tests.test_ten_minute_m2_dashboard -v
```

Expected: all rendering fixtures pass.

**Step 5: Commit**

```bash
git add scripts/lib/ten_minute_m2_dashboard.py tests/test_ten_minute_m2_dashboard.py
git commit -m "feat: render three-model lifecycle dashboard"
```

### Task 7: Add the three-model card to the existing terminal entry point

**Files:**
- Modify: `scripts/start_ten_minute_pricing_display.sh`
- Modify: `tests/start_services_script.rs`

**Step 1: Write failing display integration tests**

Assert the entry point:

- keeps `scripts/start_ten_minute_pricing_display.sh` as the user command;
- watches `m2_live_shadow_state_v1.json` and `m2_future_oos_report_v2.json` in its display signature;
- invokes `scripts/lib/ten_minute_m2_dashboard.py` from the single display loop;
- labels Model 1/2/3 with their actual frozen candidate names;
- shows start time, prediction time, target/settlement time, prices, outcome, hit/miss, and Brier;
- preserves event-driven deduplication and the 30-second heartbeat;
- contains no `.worktrees` path and no actionable strategy wording.

**Step 2: Run test to verify it fails**

Run:

```bash
cargo test --test start_services_script ten_minute_display
```

Expected: new three-model assertions fail.

**Step 3: Integrate the formatter**

Add configurable paths:

```bash
M2_OUTPUT_DIR="${M2_OUTPUT_DIR:-logs/ten_minute_m2_future_oos_v2}"
M2_LIVE_STATE_PATH="${M2_LIVE_STATE_PATH:-${M2_OUTPUT_DIR}/m2_live_shadow_state_v1.json}"
M2_REPORT_PATH="${M2_REPORT_PATH:-${M2_OUTPUT_DIR}/m2_future_oos_report_v2.json}"
```

Include both files in `file_signature`, render the three-model block only when its signature changes or at heartbeat, and show an explicit `等待后台首次出数` line when state is absent. Keep all terminal output serialized through the existing display process.

**Step 4: Run syntax and display tests**

Run:

```bash
bash -n scripts/start_ten_minute_pricing_display.sh
cargo test --test start_services_script ten_minute_display
python3 -m unittest tests.test_ten_minute_m2_dashboard -v
```

Expected: syntax, entry-point contract, and rendering tests pass.

**Step 5: Commit**

```bash
git add scripts/start_ten_minute_pricing_display.sh tests/start_services_script.rs
git commit -m "feat: show three-model shadow dashboard"
```

### Task 8: Verify replay, restart, and one-click behavior

**Files:**
- Modify if required by evidence: files from Tasks 2-7 only
- Update: `docs/plans/2026-08-14-ten-minute-three-model-shadow-dashboard-design.md`

**Step 1: Run formatting and all focused tests**

Run:

```bash
cargo fmt --all -- --check
cargo test --test ten_minute_m2_dataset --test ten_minute_m2_model --test ten_minute_m2_training --test ten_minute_m2_artifact --test ten_minute_m2_future_oos --test ten_minute_m2_live_shadow --test ten_minute_m2_cli --test start_services_script
python3 -m unittest tests.test_ten_minute_m2_dashboard -v
bash -n scripts/start_ten_minute_m2_future_oos.sh scripts/start_ten_minute_m2_shadow.sh scripts/start_all_strategy_research.sh scripts/start_ten_minute_pricing_display.sh
```

Expected: all commands exit zero.

**Step 2: Replay immutable real inputs into a temporary output directory**

Initialize/copy the frozen identity and models into a `mktemp -d` directory, run shadow update twice at the same causal timestamp, and compare the state and CSV prediction keys.

Expected: the second update changes no frozen prediction and appends no duplicate candidate/event row.

**Step 3: Run the full Rust suite**

Run:

```bash
cargo test
```

Expected: complete suite passes.

**Step 4: Run an interactive one-click smoke test**

Run:

```bash
NO_COLOR=1 DISPLAY_INTERVAL_SEC=1 bash scripts/start_ten_minute_pricing_display.sh
```

Observe at least one dashboard render, then send one Ctrl-C.

Expected: the terminal shows window start/target, Model 1/2/3 wait or probability rows, last settlement/result, OOS metrics, and research-only safety text; all direct child processes stop cleanly on one signal.

**Step 5: Record verified evidence and commit**

Append the actual commands/results and live artifact paths to the design document, then run:

```bash
git add docs/plans/2026-08-14-ten-minute-three-model-shadow-dashboard-design.md
git commit -m "docs: record three-model dashboard verification"
```

**Step 6: Final isolation check**

Run:

```bash
git diff 06f9646e -- src/alpha src/paper.rs src/live.rs src/strategy.rs config.yaml
rg -n "\.worktrees|actionable=true" scripts/start_ten_minute_m2_shadow.sh scripts/start_ten_minute_pricing_display.sh src/research/ten_minute_m2
git status --short --branch
```

Expected: no execution/config behavior change, no temporary worktree path, no actionable M2/M3 output, and only the user's pre-existing untracked artifact directories remain.
