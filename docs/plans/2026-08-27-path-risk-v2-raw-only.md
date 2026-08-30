# Path Risk V2 Raw-only Implementation Plan

> **For Claude:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task.

**Goal:** Retire Path Risk V2 post-calibration from the current inference/OOS path while preserving byte-equivalent raw P50/P80/P95 predictions and V1 historical readability.

**Architecture:** Add an explicit raw-only V2 prediction and OOS protocol instead of changing V1 semantics in place. Reuse the frozen V1 phase models and regime boundaries, but never apply coverage corrections in V2; retain V1 structs/readers only for historical audit. Start a new identity-bound Future OOS ledger with unchanged research-only gates.

**Tech Stack:** Rust, Serde JSON/CSV, Clap CLI, Python terminal renderer, Bash launchers, Cargo tests, pytest.

---

## Latest checkpoint — 2026-08-27 (manual launch ready)

- Tasks 1–4 complete: raw-only prediction/report, frozen V2 identity, isolated next-complete-window
  initialization, durable prediction ledger/recovery, settlement, CLI and launchers are wired.
- New command: `bash scripts/start_path_risk_v2_raw_oos.sh` in this worktree. Defaults to a separate
  canonical `logs/ten_minute_path_risk_v2_raw_future_oos_v2` directory; never appends to V1 history.
- Legacy `oos-v2 status` remains read-only; legacy init/update explicitly reject writes and point to
  `oos-raw-v2`. Existing frozen candidate bytes/raw model coefficients are unchanged.
- Dashboard reads the V2 identity cutoff: before collection starts it announces the first complete
  window and counts down to its start, rather than claiming skipped M2/M3 observations are due.
- Task 5 verification passed: workspace check and all-target tests with `research-cli`, release builds
  for both binaries, formatting, shell syntax, CLI tests (9), launcher tests (5), dashboard tests (14),
  and raw recorder tests (7). Initial sandbox-only TCP mock failures were rerun with approved local
  socket access; the full approved workspace run exited successfully.
- Read-only production golden replay: 334 recorded phase predictions bit-identical; 316 settled rows,
  154 complete windows and all 48 raw metric cells bit-identical. No historical files were written.
- Actual release init/update/status and one-shot launcher tested only in
  `/tmp/path-risk-raw-launch-check.d2Y1uW`; initialized zero predictions, no old-window backfill,
  and correct upcoming-window display. This is startup verification, not new live OOS evidence.
- No production process was started/stopped/restarted. Long-running cutover remains the user's manual
  action. No claim of two-hour live validation, statistical quality improvement or trading readiness.
- Existing unused-import compiler warnings in the shared CLI remain outside this change.

## Previous checkpoint — 2026-08-27

- Task 1 complete (`bf937e2`): raw-only inference, explicit V2 prediction, no correction-table dependency.
- Task 3 renderer support complete (`04a9a2b`): both prediction and settlement use V2 raw fields;
  complete unversioned V1 shapes remain historical-only compatible. Unknown/malformed V2 fails closed.
  This display preparation was done before the recorder migration so it can be tested independently.
- Task 2 **partially complete**: separate strict V2 event/state/report contracts and pure raw-only
  report calculation in `raw_oos.rs` / `raw_oos/report.rs`. Reuses the existing pinball function.
  Reports preserve sample/regime/coverage/improvement thresholds and remain non-actionable even
  when synthetic release thresholds pass. Frozen baseline constants are scored on identical future
  observations; missing or duplicated baseline cells block improvement claims.
- Task 2 **remaining**: V2 identity hash and frozen-asset checks, isolated initialization, next-complete-window
  cutoff, ledger/state crash recovery, settlement updates, V1 read-only CLI compatibility and V2 routing.
- Task 4 and Task 5 release/cutover remain pending. Existing launchers still run V1; no current process,
  canonical model, historical ledger or data directory was modified. No V2 OOS collection is claimed yet.

Verified at this checkpoint:

- `cargo fmt --check` and `cargo check --workspace --all-targets`: passed.
- Raw report tests 8, legacy OOS tests 6, volatility-head tests 8: passed (22 total).
- Dashboard tests 12, architecture tests 156, existing launcher tests 4: passed.
- Opt-in read-only golden audit: 330 captured phase predictions bit-identical; 314 settled rows,
  153 complete windows, all 48 raw metric cells bit-identical to the saved V1 raw metrics.
  The report audit projects records only in test memory; it neither rewrites data nor counts as new OOS.
- Full workspace test execution, release build and temporary V2 initialization have **not** run yet.

### Task 1: Lock the raw-only prediction contract

**Files:**
- Modify: `crates/trading-research/src/ten_minute_path_risk_v2/volatility_head.rs`
- Modify: `crates/trading-research/src/ten_minute_path_risk_v2/mod.rs`
- Test: `tests/ten_minute_path_risk_v2_volatility_head.rs`

**Step 1: Write the failing tests**

Add tests asserting that a fixed V1 artifact/input produces a V2 prediction whose
`upper_bps/lower_bps` exactly equal V1 `raw_upper_bps/raw_lower_bps`, and that serialized V2
JSON contains no `calibrated_*` keys.

**Step 2: Run the focused test and verify RED**

Run: `cargo test --test ten_minute_path_risk_v2_volatility_head raw_only`

Expected: compilation/test failure because the V2 prediction type and inference function do not exist.

**Step 3: Implement the minimal raw-only protocol**

Add `PathRiskV2LivePredictionV2` with `upper_bps/lower_bps` and a prediction function that reuses
the existing phase model, predicted scale, regime boundaries and raw quantile calculation without
calling `calibrate_path_quantiles`.

**Step 4: Run focused tests and verify GREEN**

Run: `cargo test --test ten_minute_path_risk_v2_volatility_head raw_only`

Expected: PASS.

**Step 5: Commit**

```bash
git add crates/trading-research/src/ten_minute_path_risk_v2 tests/ten_minute_path_risk_v2_volatility_head.rs
git commit -m "feat: add raw-only path risk v2 prediction"
```

### Task 2: Add an isolated raw-only Future OOS ledger

**Files:**
- Modify: `crates/trading-research/src/ten_minute_path_risk_v2/future_oos.rs`
- Modify: `crates/trading-research/src/ten_minute_path_risk_v2/future_oos/persistence.rs`
- Modify: `crates/trading-research/src/ten_minute_path_risk_v2/future_oos/report.rs`
- Modify: `crates/trading-research/src/command_dispatch/ten_minute/path_risk_v2.rs`
- Test: `tests/ten_minute_path_risk_v2_future_oos.rs`

**Step 1: Write failing identity and metric tests**

Assert that V2 state rejects a V1 identity, V2 event JSON contains only raw-only predictions, and
the report computes Pinball/coverage from `upper_bps/lower_bps`. Assert the blocker name is
`pinball_improvement_below_10pct`, not the calibrated variant.

**Step 2: Run and verify RED**

Run: `cargo test --test ten_minute_path_risk_v2_future_oos raw_only`

Expected: FAIL because V2 identity/state/report do not exist.

**Step 3: Implement V2 persistence and report selection**

Introduce V2 schema constants and identity binding for raw-only output. Keep legacy V1 deserialization
available, but never load V1 events into a V2 state. Replace calibrated metric selection with direct
raw-only quantiles and preserve all existing sample/regime/coverage release thresholds.

**Step 4: Run and verify GREEN**

Run: `cargo test --test ten_minute_path_risk_v2_future_oos raw_only`

Expected: PASS.

**Step 5: Commit**

```bash
git add crates/trading-research/src/ten_minute_path_risk_v2 tests/ten_minute_path_risk_v2_future_oos.rs
git commit -m "feat: isolate raw-only path risk future oos"
```

### Task 3: Make the dashboard raw-only

**Files:**
- Modify: `scripts/lib/ten_minute_path_risk_v2_dashboard.py`
- Modify: `scripts/tests/test_ten_minute_path_risk_v2_dashboard.py`

**Step 1: Write failing renderer tests**

Use V2 fixtures containing `upper_bps/lower_bps`; assert prediction and settlement comparison output
contains the expected values and never contains `calibrated` or legacy calibrated fields.

**Step 2: Run and verify RED**

Run: `python3 -m unittest scripts.tests.test_ten_minute_path_risk_v2_dashboard`

Expected: FAIL because the renderer still reads `calibrated_*`.

**Step 3: Implement minimal V2 rendering with V1 audit fallback**

Render V2 fields directly. Limit V1 fallback to explicitly identified historical V1 records; do not
silently reinterpret missing V2 fields.

**Step 4: Run and verify GREEN**

Run: `python3 -m unittest scripts.tests.test_ten_minute_path_risk_v2_dashboard`

Expected: PASS.

**Step 5: Commit**

```bash
git add scripts/lib/ten_minute_path_risk_v2_dashboard.py scripts/tests/test_ten_minute_path_risk_v2_dashboard.py
git commit -m "fix: display raw-only path risk ranges"
```

### Task 4: Start a clean V2 OOS path

**Files:**
- Modify: `scripts/start_ten_minute_path_risk_v2_future_oos.sh`
- Modify: `scripts/start_path_risk_v2_live_oos.sh`
- Modify: `tests/start_ten_minute_path_risk_v2_future_oos_script.rs`
- Test live launcher through: `tests/start_ten_minute_path_risk_v2_future_oos_script.rs`

**Step 1: Write failing launcher tests**

Assert the default output is a new `ten_minute_path_risk_v2_raw_future_oos_v2` directory, the launcher
selects the V2 command/protocol, and it never writes or backfills the V1 directory.

**Step 2: Run and verify RED**

Run: `cargo test --test start_ten_minute_path_risk_v2_future_oos_script`

Expected: FAIL on the legacy output path/protocol.

**Step 3: Implement thin launcher changes**

Change only V2 command/output defaults and visible raw-only startup wording. Preserve producer ownership,
freshness checks, cleanup, research-only state and all explicit overrides.

**Step 4: Run and verify GREEN**

Run: `bash -n scripts/start_ten_minute_path_risk_v2_future_oos.sh scripts/start_path_risk_v2_live_oos.sh`

Run: `cargo test --test start_ten_minute_path_risk_v2_future_oos_script`

Expected: PASS.

**Step 5: Commit**

```bash
git add scripts/start_ten_minute_path_risk_v2_future_oos.sh scripts/start_path_risk_v2_live_oos.sh tests
git commit -m "feat: launch clean raw-only path risk oos"
```

### Task 5: Regression, artifact identity and handoff

**Files:**
- Modify: `README.md` only if the documented command or output path changes
- Create: `artifacts/research_runs/...` only through the supported immutable publication command; never edit frozen JSON manually

**Step 1: Run formatting and focused suites**

Run: `cargo fmt --check`

Run: `cargo test -p trading-research ten_minute_path_risk_v2`

Run: `cargo test --test ten_minute_path_risk_v2_volatility_head --test ten_minute_path_risk_v2_future_oos`

Run: `python3 -m unittest scripts.tests.test_ten_minute_path_risk_v2_dashboard`

Expected: all PASS.

**Step 2: Verify historical compatibility and golden equality**

Load the frozen V1 candidate and old V1 state/report fixtures. Confirm V2 raw-only predictions match
V1 raw predictions exactly for all golden inputs, and confirm no V2 output contains calibrated fields.

**Step 3: Build release binaries**

Run: `cargo build --release --features research-cli --bin trading_system --bin trading_research`

Expected: PASS.

**Step 4: Perform a one-shot dry initialization in a temporary output directory**

Use the canonical feature/settlement tapes read-only and a temporary V2 OOS directory. Confirm no old
window is backfilled and no live trading process is started.

**Step 5: Commit documentation and verification evidence**

```bash
git add README.md docs/plans
git commit -m "docs: document raw-only path risk oos"
```

Do not stop the currently running V1 Path Risk process or switch the canonical long-running output until
the user explicitly authorizes the brief restart after verification.
