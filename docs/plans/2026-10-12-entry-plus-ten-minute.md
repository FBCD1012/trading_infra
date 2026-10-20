# Entry-Plus-Ten-Minute Rolling Decision Implementation Plan

> **For Claude:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task.

**Goal:** Build a research-only model and Future OOS pipeline that predicts BTCUSDT perpetual direction from the actual third-minute entry reference to exactly ten minutes after that entry.

**Architecture:** Add a new, versioned `rolling_entry_10m.v1` research family alongside the existing fixed-window pipeline. Reuse frozen M2/M3 + Path and trade/depth feature producers only as causal inputs, rebuild labels from committed perpetual aggTrade evidence, train a direct nonlinear rolling model with exact missing-depth fallback, and run it through a separate prospective recorder and compact research CLI.

**Tech Stack:** Rust workspace (`trading-core`, `trading-infra`, `trading-research`), serde JSON artifacts, existing committed aggTrade evidence/Raw Tape, existing tree and metric utilities, Bash/Python operator launcher tests.

---

## Safety And Scope

- Work in the existing checkout because the required frozen models, continuous-depth collector, and research modules are currently uncommitted; do not create a clean worktree that omits them.
- Do not modify or delete current fixed-window artifacts, continuous-state artifacts, predictions, settlements, logs, or samples.
- Do not stop or restart a running collector while implementing or testing.
- New status remains `RESEARCH ONLY · NO TRADE`; no exchange account or order API is added.
- Preserve the current dirty tree. Stage and commit only files named by each task.

### Task 1: Define The Rolling Entry Contract And Path Labels

**Files:**
- Create: `crates/trading-research/src/rolling_entry.rs`
- Create: `crates/trading-research/src/rolling_entry/contracts.rs`
- Create: `crates/trading-research/tests/rolling_entry_contract.rs`
- Modify: `crates/trading-research/src/lib.rs`

**Step 1: Write the failing contract tests**

Cover the exact target distinction and boundary selection:

```rust
#[test]
fn entry_plus_ten_is_not_window_plus_ten() {
    let id = RollingEntryIdentity::new(1_791_771_600_000, 1_791_771_781_537, 8_384_460);
    assert_eq!(id.planned_decision_ms, 1_791_771_781_000);
    assert_eq!(id.target_ms, 1_791_772_381_537);
    assert_ne!(id.target_ms, id.window_start_ms + 600_000);
}

#[test]
fn ten_twenty_case_has_distinct_fixed_and_rolling_labels() {
    assert_eq!(classify(83_944.9, 83_818.4), Outcome::Down);
    assert_eq!(classify(83_844.6, 83_915.6), Outcome::Up);
}
```

Also test decision at `T0+181s`, admission deadline `T0+182s`, first trade at/after boundary, 2-second reference tolerance, flat outcome, invalid prices, event-time ordering, and finite path metrics.

**Step 2: Run the focused tests and verify RED**

Run:

```bash
cargo test --offline -p trading-research --test rolling_entry_contract -j1
```

Expected: compile failure because `rolling_entry` does not exist.

**Step 3: Implement the minimal pure contract**

Define:

```rust
pub const PROTOCOL: &str = "rolling_entry_10m.v1";
pub const DECISION_OFFSET_MS: i64 = 181_000;
pub const ADMISSION_DEADLINE_OFFSET_MS: i64 = 182_000;
pub const HOLD_MS: i64 = 600_000;
pub const REFERENCE_TOLERANCE_MS: i64 = 2_000;

pub struct TradeReference {
    pub aggregate_trade_id: i64,
    pub event_time_ms: i64,
    pub received_at_ms: i64,
    pub price: f64,
}

pub struct PathOutcome {
    pub outcome: Outcome,
    pub return_bps: f64,
    pub mfe_bps: f64,
    pub mae_bps: f64,
    pub time_to_mfe_ms: i64,
    pub time_to_mae_ms: i64,
    pub favorable_then_crossed_entry: bool,
}
```

Keep these as research contracts. Do not place model inference or I/O in the contract module.

**Step 4: Run the focused tests and verify GREEN**

Run the same command. Expected: all rolling-entry contract tests pass.

**Step 5: Commit only Task 1 files**

```bash
git add crates/trading-research/src/lib.rs crates/trading-research/src/rolling_entry.rs crates/trading-research/src/rolling_entry/contracts.rs crates/trading-research/tests/rolling_entry_contract.rs
git commit -m "feat(research): define rolling entry ten minute contract"
```

### Task 2: Build Causal Rows From Frozen Context And aggTrade Evidence

**Files:**
- Create: `crates/trading-research/src/rolling_entry/dataset.rs`
- Create: `crates/trading-research/tests/rolling_entry_dataset.rs`
- Read/reuse: `crates/trading-infra/src/agg_trade_compact.rs`
- Read/reuse: `crates/trading-research/src/continuous_trade_gate/collection.rs`

**Step 1: Write failing dataset tests**

Use temporary fixture files, never canonical logs. Test:

- exact first trade at/after decision is selected as entry;
- exact first trade at/after `entry_event_time+600s` is selected as target;
- a 2,001ms-late entry/target is rejected;
- every feature `as_of_ms <= planned_decision_ms`;
- causal microstructure horizons are exactly 5/15/30/60/120/180 seconds;
- the six most recent closed one-minute candles and five-/ten-/twenty-minute state summaries are present;
- fewer than twenty continuous pre-decision minutes, or any missing closed one-minute bucket, rejects the row;
- target/path events never enter the feature vector;
- duplicate window or trade identity is rejected;
- missing depth produces `depth=None` plus a reason, not zero-filled features;
- the recorded 10:23 case produces rolling `UP` while its imported fixed-window context remains bearish.

**Step 2: Verify RED**

```bash
cargo test --offline -p trading-research --test rolling_entry_dataset -j1
```

Expected: missing dataset builder/types.

**Step 3: Implement a streaming evidence join**

Add `RollingEntryRowV1` with separate fields for:

- source window and planned decision;
- entry and target `TradeReference` identities;
- frozen fixed-window context and original prediction;
- trade features;
- optional continuous-depth vector and rejection reason;
- realized pre-entry displacement/range;
- `PathOutcome` and provenance tier.

Consume compact hourly aggTrade partitions through the existing infra reader. Do not load the multi-gigabyte CSV into memory. Select references in event-time order and reject non-monotonic or checksum-invalid evidence.

**Step 4: Verify GREEN and fixture determinism**

```bash
cargo test --offline -p trading-research --test rolling_entry_dataset -j1
```

Expected: all tests pass and repeated fixture construction is byte-identical.

**Step 5: Commit Task 2**

```bash
git add crates/trading-research/src/rolling_entry/dataset.rs crates/trading-research/tests/rolling_entry_dataset.rs
git commit -m "feat(research): build causal rolling entry dataset"
```

### Task 3: Add Rolling Core And Optional Depth Enhancement

**Files:**
- Create: `crates/trading-research/src/rolling_entry/model.rs`
- Create: `crates/trading-research/src/rolling_entry/training.rs`
- Create: `crates/trading-research/tests/rolling_entry_training.rs`
- Read/reuse: `crates/trading-research/src/microstructure_joint_model.rs`
- Read/reuse: `crates/trading-research/src/dynamic_wall_gate.rs`

**Step 1: Write failing model tests**

Test:

- rolling probability is fitted directly against the rolling outcome;
- original fixed-window probability is only a feature;
- missing depth returns the rolling-core probability bit-for-bit;
- eligible depth can change the probability only through the fitted enhancement;
- model rejects wrong feature protocol, cutoff, identity, NaN, future row, and wrong target horizon;
- deterministic training produces byte-identical artifacts.

**Step 2: Verify RED**

```bash
cargo test --offline -p trading-research --test rolling_entry_training -j1
```

**Step 3: Implement the minimal candidate family**

Train and persist:

```rust
pub struct RollingEntryModelV1 {
    pub protocol: String,
    pub feature_protocol: String,
    pub trained_through_ms: i64,
    pub feature_names: Vec<String>,
    pub rolling_core: TreeEnsemble,
    pub depth_enhancement: Option<DepthEnhancement>,
    pub calibration: Calibration,
    pub actionable: bool,
}
```

Use capped shallow trees and minimum leaf sizes. Include logistic regression and unchanged fixed-window output as report-only baselines. Do not use test folds to pick features, tree depth, thresholds, or calibration.

**Step 4: Verify GREEN**

Run the focused test plus the current continuous gate regression:

```bash
cargo test --offline -p trading-research --test rolling_entry_training -j1
cargo test --offline -p trading-research --lib continuous_trade_gate -j1
```

**Step 5: Commit Task 3**

```bash
git add crates/trading-research/src/rolling_entry/model.rs crates/trading-research/src/rolling_entry/training.rs crates/trading-research/tests/rolling_entry_training.rs
git commit -m "feat(research): train direct rolling entry model"
```

### Task 4: Produce Reproducible Walk-Forward Research Artifacts

**Files:**
- Create: `crates/trading-research/src/bin/rolling_entry_research.rs`
- Create: `scripts/run_rolling_entry_research.sh`
- Create: `scripts/audit_rolling_entry_artifact.mjs`
- Create: `crates/trading-research/tests/rolling_entry_artifact.rs`

**Step 1: Write failing artifact tests**

Require immutable files:

- `protocol.json`
- `dataset.json`
- `model.json`
- `predictions.json`
- `report.json`
- `evidence.json`
- `verification.json`

Verify hashes, cutoff ordering, chronological folds, ten-minute embargo, identical event cohorts, no `actionable=true`, and no fixed-window target masquerading as rolling.

**Step 2: Verify RED**

```bash
cargo test --offline -p trading-research --test rolling_entry_artifact -j1
```

**Step 3: Implement research runner and audit**

The report must include probability metrics, selected-threshold metrics, MAE/MFE, reversal-through-entry rate, fees/slippage scenario, drawdown, uncertainty, coverage by day/session/volatility/direction/depth eligibility, and rejection reasons.

Require explicit source paths and output staging directory. Publish atomically only after the audit passes. Never overwrite an existing artifact identity.

**Step 4: Run historical research without promotion**

```bash
TRADING_RUNTIME_ROOT="$PWD" bash scripts/run_rolling_entry_research.sh
```

Expected: either a fully audited research artifact or a clear `INSUFFICIENT_ROLLING_ROWS`/coverage blocker. Do not lower minimums in response.

**Step 5: Commit Task 4**

```bash
git add crates/trading-research/src/bin/rolling_entry_research.rs scripts/run_rolling_entry_research.sh scripts/audit_rolling_entry_artifact.mjs crates/trading-research/tests/rolling_entry_artifact.rs
git commit -m "feat(research): add rolling entry walk forward report"
```

### Task 5: Implement A Separate Prospective Future OOS Recorder

**Files:**
- Create: `crates/trading-research/src/rolling_entry/live.rs`
- Create: `crates/trading-research/src/rolling_entry/live/input.rs`
- Create: `crates/trading-research/src/rolling_entry/live/recorder.rs`
- Create: `crates/trading-research/src/rolling_entry/live/reporting.rs`
- Create: `crates/trading-research/src/bin/rolling_entry_future_oos.rs`
- Create: `crates/trading-research/tests/rolling_entry_future_oos.rs`

**Step 1: Write failing lifecycle tests**

Cover:

- process starts before source window and decision deadline;
- feature freeze completes before entry-reference attachment;
- prediction is atomically durable before target evidence is available;
- pending settlement survives restart;
- duplicate predictions/settlements are idempotent;
- missed decisions never backfill as Future OOS;
- source/model/output identity mismatches fail closed;
- stale/late/discontinuous trade evidence creates explicit rejection records;
- Ctrl-C drains owned state without stopping reused collectors.

**Step 2: Verify RED**

```bash
cargo test --offline -p trading-research --test rolling_entry_future_oos -j1
```

**Step 3: Implement recorder and settlement lifecycle**

Use a new output identity containing:

```json
{
  "target": "entry_reference_event_time+600s",
  "decision": "source_window_t0+181s",
  "actionable": false,
  "protocol": "rolling_entry_10m.v1"
}
```

Persist prediction evidence, then pending settlement, then immutable settlement. Keep full-cohort and threshold-selected statistics separate.

**Step 4: Verify GREEN and replay safety**

Run the focused test twice against temporary output copies. Expected: same records, no duplicates, and pending rows settle exactly once.

**Step 5: Commit Task 5**

```bash
git add crates/trading-research/src/rolling_entry/live.rs crates/trading-research/src/rolling_entry/live/input.rs crates/trading-research/src/rolling_entry/live/recorder.rs crates/trading-research/src/rolling_entry/live/reporting.rs crates/trading-research/src/bin/rolling_entry_future_oos.rs crates/trading-research/tests/rolling_entry_future_oos.rs
git commit -m "feat(research): record rolling entry Future OOS"
```

### Task 6: Add Compact Research CLI Without Trade Semantics

**Files:**
- Create: `crates/trading-research/src/rolling_entry/live/cli.rs`
- Create: `crates/trading-research/tests/rolling_entry_cli.rs`

**Step 1: Write failing CLI tests**

Assert exactly four stable lines and event-driven redraw. Required wording:

- `预测多` or `预测空`, never `开多`/`开空`;
- entry reference and entry-plus-ten target time;
- fixed-window output labeled only as `窗口背景`;
- realized pre-entry displacement and depth availability;
- MAE/reversal risk or `风险证据不足`;
- `RESEARCH ONLY · NO TRADE`;
- graceful one-frame shutdown without repeated `^C` or scroll spam.

**Step 2: Verify RED**

```bash
cargo test --offline -p trading-research --test rolling_entry_cli -j1
```

**Step 3: Implement minimal renderer**

Render only when state changes or once per bounded heartbeat. Keep predicates and threshold decisions out of the CLI; it projects persisted recorder state.

**Step 4: Verify GREEN**

Run the focused test in TTY and non-TTY fixtures.

**Step 5: Commit Task 6**

```bash
git add crates/trading-research/src/rolling_entry/live/cli.rs crates/trading-research/tests/rolling_entry_cli.rs
git commit -m "feat(research): add rolling entry research cli"
```

### Task 7: Add A Safe Operator Launcher

**Files:**
- Create: `scripts/start_rolling_entry_oos_live.sh`
- Create: `scripts/lib/rolling_entry_launcher.py`
- Create: `scripts/tests/test_rolling_entry_launcher.py`

**Step 1: Write failing launcher tests**

Test cold start, reuse of a healthy collector, stale collector rejection, model/artifact mismatch, duplicate lock, child failure, SIGINT/SIGTERM, no unrelated process termination, and preservation of pending settlement/output files.

**Step 2: Verify RED**

```bash
python3 -m unittest scripts.tests.test_rolling_entry_launcher -v
```

**Step 3: Implement the self-contained operator entrypoint**

The launcher must:

- discover or start only required market/feature producers;
- wait on process, identity, freshness, continuity, and preheat;
- launch the rolling OOS recorder in a new output root;
- supervise owned/reused dependencies without restart storms;
- stop and reap only owned children on one Ctrl-C;
- leave recoverable locks and explicit logs on failure.

**Step 4: Verify GREEN and shell syntax**

```bash
python3 -m unittest scripts.tests.test_rolling_entry_launcher -v
bash -n scripts/start_rolling_entry_oos_live.sh
```

**Step 5: Commit Task 7**

```bash
git add scripts/start_rolling_entry_oos_live.sh scripts/lib/rolling_entry_launcher.py scripts/tests/test_rolling_entry_launcher.py
git commit -m "feat: add rolling entry OOS launcher"
```

### Task 8: Full Verification And Research-Only Handoff

**Files:**
- Modify: `docs/plans/2026-10-12-entry-plus-ten-minute.md` only to append verified evidence

**Step 1: Run formatting and focused suites**

```bash
cargo fmt --all -- --check
cargo test --offline -p trading-research --test rolling_entry_contract -j1
cargo test --offline -p trading-research --test rolling_entry_dataset -j1
cargo test --offline -p trading-research --test rolling_entry_training -j1
cargo test --offline -p trading-research --test rolling_entry_artifact -j1
cargo test --offline -p trading-research --test rolling_entry_future_oos -j1
cargo test --offline -p trading-research --test rolling_entry_cli -j1
python3 -m unittest scripts.tests.test_rolling_entry_launcher -v
```

Expected: all pass with no canonical data mutation.

**Step 2: Run affected crate checks**

```bash
cargo check --offline -p trading-research --all-targets -j1
cargo test --offline -p trading-research --lib -j1
```

Record exact pass/fail/ignored counts. Do not claim workspace-wide verification unless it is actually run.

**Step 3: Independently audit the artifact and executable**

Verify source/model/producer hashes, output identity, cutoff, prospective clock, pending settlement replay, missing-depth fallback, and the 10:23 regression case. Confirm current collectors and old artifacts are unchanged.

**Step 4: Run an isolated short lifecycle test**

Use a new output directory. Confirm readiness, a genuinely future prediction if time permits, compact CLI, one Ctrl-C, and preserved data. Do not call a historical replay Future OOS.

**Step 5: Append evidence and commit**

```bash
git add docs/plans/2026-10-12-entry-plus-ten-minute.md
git commit -m "docs: record rolling entry verification"
```

## Release Gate

Completion of this plan produces a research pipeline, not a live strategy. A later promotion decision must separately establish representative Future OOS size, calibration stability, high-confidence error, MAE/MFE behavior, fee-adjusted expectancy, drawdown limits, and explicit execution authority.
