# Crowd Entry Monte Carlo Input Reservoir Implementation Plan

> **For Claude:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task.

**Goal:** Give the isolated Crowd Entry runtime a stable, auditable 60-second aggregate-trade input reservoir so one fixed Monte Carlo estimate is frozen per ten-minute contract without modifying the shared liquidity service.

**Architecture:** Crowd Entry ingests overlapping short liquidity snapshots into a bounded in-memory reservoir keyed by aggregate trade ID. The runtime builds Monte Carlo inputs from an immutable reservoir snapshot, records the exact frozen input once, restores pending frozen path tracking from its isolated settlement database, and emits throttled numeric readiness progress instead of blocker spam. The shared liquidity snapshot contract remains two seconds.

**Tech Stack:** Rust, Tokio, serde, CSV append/rotation, SQLite settlement kernel, existing Crowd Entry Monte Carlo and path modules.

---

## Engineering Constraints

- Work only in `/private/tmp/trading-system-crowd-path-monte-carlo` on branch `codex/crowd-path-monte-carlo`.
- Follow @superpowers:test-driven-development for every behavior change.
- Follow @trading-system-engineering for module ownership, isolated outputs, terminology, and verification.
- Do not start, stop, signal, or rebuild the user's running liquidity or strategy processes.
- Do not add a Binance connection or a new operating-system process.
- Do not weaken readiness gates or emit fallback probabilities.
- Preserve fixed ten-minute settlement against `window_open_price`.
- Preserve the existing two-axis `settlement relation x path mechanism` classification.

### Task 1: Restore the shared liquidity snapshot boundary

The feature branch currently changes the shared producer window from two seconds
to sixty seconds. Remove that cross-module behavior change before building the
consumer-local solution.

**Files:**

- Modify: `src/liquidity/engine/snapshot.rs:25`
- Test: `src/liquidity/engine/snapshot.rs:187-225`

**Step 1: Change the existing test to describe the required shared contract**

Replace the sixty-second test with:

```rust
#[test]
fn recent_agg_trade_snapshot_preserves_two_second_service_window() {
    let now = Utc.timestamp_millis_opt(1_800_000).single().unwrap();
    let mut buffer = RollingBuffer::new(8);
    buffer.push(trade(1, now - Duration::milliseconds(2_001)));
    buffer.push(trade(2, now - Duration::milliseconds(2_000)));
    buffer.push(trade(3, now - Duration::milliseconds(250)));

    let ids = recent_agg_trade_snapshots(&buffer, now)
        .into_iter()
        .map(|trade| trade.aggregate_trade_id.unwrap())
        .collect::<Vec<_>>();

    assert_eq!(ids, vec![2, 3]);
}
```

**Step 2: Run the test and verify it fails**

Run:

```bash
cargo test --lib liquidity::engine::snapshot::tests::recent_agg_trade_snapshot_preserves_two_second_service_window -- --nocapture
```

Expected: FAIL because the current feature branch still retains the trade at
`now - 2_001ms`.

**Step 3: Restore the producer constant**

```rust
const RECENT_AGG_TRADES_WINDOW_MS: i64 = 2_000;
const MAX_RECENT_AGG_TRADES: usize = 4_096;
```

Do not modify the API schema or maximum count.

**Step 4: Run the focused test**

Run the command from Step 2.

Expected: PASS.

**Step 5: Commit**

```bash
git add src/liquidity/engine/snapshot.rs
git commit -m "fix: preserve shared liquidity snapshot boundary"
```

### Task 2: Build the isolated rolling trade reservoir

**Files:**

- Create: `src/crowd_entry/trade_reservoir.rs`
- Modify: `src/crowd_entry/mod.rs`
- Test: `src/crowd_entry/trade_reservoir.rs`

**Step 1: Write failing reservoir tests**

Cover these exact cases:

```rust
#[test]
fn overlapping_short_snapshots_accumulate_without_duplicates() {
    let mut reservoir = TradeReservoir::default();
    reservoir.observe(10_000, vec![trade(1, 8_500, false), trade(2, 9_000, true)]);
    let snapshot = reservoir.observe(
        11_000,
        vec![trade(2, 9_000, true), trade(3, 10_500, false)],
    );

    assert_eq!(snapshot.trades.iter().map(|t| t.aggregate_trade_id).collect::<Vec<_>>(), vec![1, 2, 3]);
    assert_eq!(snapshot.diagnostics.retained_trade_count, 3);
    assert_eq!(snapshot.diagnostics.duplicate_count, 1);
}

#[test]
fn retention_and_capacity_remove_the_oldest_trades() {
    let mut reservoir = TradeReservoir::new(60_000, 3);
    reservoir.observe(100_000, vec![
        trade(1, 39_999, false),
        trade(2, 40_000, true),
        trade(3, 80_000, false),
        trade(4, 90_000, true),
        trade(5, 99_000, false),
    ]);

    let snapshot = reservoir.snapshot(100_000);
    assert_eq!(snapshot.trades.iter().map(|t| t.aggregate_trade_id).collect::<Vec<_>>(), vec![3, 4, 5]);
    assert_eq!(snapshot.diagnostics.expired_count, 1);
    assert_eq!(snapshot.diagnostics.capacity_eviction_count, 1);
}

#[test]
fn invalid_future_and_conflicting_identity_records_are_rejected() {
    let mut reservoir = TradeReservoir::default();
    reservoir.observe(10_000, vec![
        trade(1, 9_000, true),
        trade(2, 10_001, false),
        MonteCarloTradeV1 { price: f64::NAN, ..trade(3, 9_500, false) },
    ]);
    let snapshot = reservoir.observe(11_000, vec![trade(1, 10_500, false)]);

    assert_eq!(snapshot.trades.len(), 1);
    assert_eq!(snapshot.diagnostics.future_rejection_count, 1);
    assert_eq!(snapshot.diagnostics.invalid_rejection_count, 1);
    assert_eq!(snapshot.diagnostics.identity_conflict_count, 1);
}
```

Also test deterministic sorting, bilateral counts and quantities, residual count,
history span, and newest-trade age.

**Step 2: Run the tests and verify they fail to compile**

Run:

```bash
cargo test --lib crowd_entry::trade_reservoir::tests -- --nocapture
```

Expected: FAIL because the module and types do not exist.

**Step 3: Implement the minimal reservoir**

Use these public structures and constants:

```rust
use std::collections::HashMap;

use crate::crowd_entry::monte_carlo_input::MonteCarloTradeV1;

pub const TRADE_RESERVOIR_RETENTION_MS: i64 = 60_000;
pub const TRADE_RESERVOIR_CAPACITY: usize = 4_096;

#[derive(Debug, Clone, Default, PartialEq, serde::Serialize)]
pub struct TradeReservoirDiagnosticsV1 {
    pub retained_trade_count: usize,
    pub residual_count: usize,
    pub aggressive_buy_count: usize,
    pub aggressive_sell_count: usize,
    pub aggressive_buy_quantity: f64,
    pub aggressive_sell_quantity: f64,
    pub history_span_ms: i64,
    pub newest_trade_age_ms: Option<i64>,
    pub duplicate_count: u64,
    pub invalid_rejection_count: u64,
    pub future_rejection_count: u64,
    pub identity_conflict_count: u64,
    pub expired_count: u64,
    pub capacity_eviction_count: u64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct TradeReservoirSnapshotV1 {
    pub observed_at_ms: i64,
    pub trades: Vec<MonteCarloTradeV1>,
    pub diagnostics: TradeReservoirDiagnosticsV1,
}

#[derive(Debug)]
pub struct TradeReservoir {
    retention_ms: i64,
    capacity: usize,
    trades_by_id: HashMap<u64, MonteCarloTradeV1>,
    counters: TradeReservoirCounters,
}
```

`observe(now_ms, trades)` validates and merges first, then prunes records older
than `now_ms - retention_ms`, sorts by `(ts_ms, aggregate_trade_id)`, and evicts
oldest records above capacity. Duplicate records increment `duplicate_count`;
the same ID with different immutable content increments
`identity_conflict_count` and preserves the first accepted record.

Implement `Default` as 60 seconds and 4,096 trades. `snapshot(now_ms)` must be
immutable except for returning naturally calculated ages; pruning happens in
`observe`.

Export it from `src/crowd_entry/mod.rs`:

```rust
pub mod trade_reservoir;
```

**Step 4: Run focused tests**

Run the command from Step 2.

Expected: PASS.

**Step 5: Commit**

```bash
git add src/crowd_entry/mod.rs src/crowd_entry/trade_reservoir.rs
git commit -m "feat: accumulate isolated Crowd Entry trade history"
```

### Task 3: Record the exact frozen Monte Carlo input

**Files:**

- Create: `src/crowd_entry/input_audit_recorder.rs`
- Modify: `src/crowd_entry/mod.rs`
- Modify: `src/crowd_entry/recorder.rs:150-205`
- Test: `src/crowd_entry/input_audit_recorder.rs`
- Test: `src/crowd_entry/recorder.rs`

**Step 1: Write failing recorder tests**

Require:

- header creation for `monte_carlo_input_snapshots_v1.csv`;
- one row per contract;
- reopening the recorder preserves idempotency;
- the row includes trade/residual/buy/sell counts, history span, rejection
  diagnostics, OI availability, depths, flow quantities, and input fingerprint;
- `CrowdEntryOutputLayout::resolve` includes the audit path in isolation checks.

Use this idempotency assertion:

```rust
let mut recorder = MonteCarloInputAuditRecorder::open(&path).unwrap();
assert!(recorder.append(&row).unwrap());
drop(recorder);
let mut recorder = MonteCarloInputAuditRecorder::open(&path).unwrap();
assert!(!recorder.append(&row).unwrap());
assert_eq!(std::fs::read_to_string(&path).unwrap().lines().count(), 2);
```

**Step 2: Run tests and verify failure**

Run:

```bash
cargo test --lib crowd_entry::input_audit_recorder::tests -- --nocapture
cargo test --lib crowd_entry::recorder::tests -- --nocapture
```

Expected: FAIL because the recorder and output-layout field do not exist.

**Step 3: Implement the audit schema and recorder**

Define:

```rust
pub const MONTE_CARLO_INPUT_AUDIT_SCHEMA_VERSION: &str =
    "crowd_entry_monte_carlo_input.v1";

pub const MONTE_CARLO_INPUT_AUDIT_CSV_HEADER: &str =
    "schema_version,contract_id,forecast_id,signal_ts_ms,window_start_ms,target_ts_ms,observed_at_ms,trade_count,residual_count,buy_count,sell_count,buy_quantity,sell_quantity,history_span_ms,newest_trade_age_ms,visible_bid_depth_qty,visible_ask_depth_qty,aggressive_buy_qty_10s,aggressive_sell_qty_10s,aggressive_buy_qty_60s,aggressive_sell_qty_60s,oi_available,input_fingerprint,diagnostics_json";
```

Implement `MonteCarloInputAuditCsvRow::new(...)` from the exact
`MonteCarloInputV1`, `TradeReservoirDiagnosticsV1`, contract identity, and OI
availability used by the successful simulation. Compute a deterministic
fingerprint from canonical serialized input fields with a local FNV-1a helper
matching the pattern used by `stable_seed` in `src/crowd_entry/monte_carlo.rs`.
Do not expose that private function or add a cryptographic dependency.

Implement the recorder like `MonteCarloProbabilityRecorder`: load existing
`contract_id` values and append with
`RotateTimestampedLegacyExtensionOnMismatch`.

Add to `CrowdEntryOutputLayout`:

```rust
pub monte_carlo_input_snapshots_csv: PathBuf,
```

Resolve it as `output_dir.join("monte_carlo_input_snapshots_v1.csv")` and include
it in `owned_paths`.

**Step 4: Run focused tests**

Run both commands from Step 2.

Expected: PASS.

**Step 5: Commit**

```bash
git add src/crowd_entry/mod.rs src/crowd_entry/recorder.rs src/crowd_entry/input_audit_recorder.rs
git commit -m "feat: audit frozen Monte Carlo inputs"
```

### Task 4: Feed Monte Carlo from the reservoir and freeze once

**Files:**

- Modify: `src/crowd_entry/runtime.rs:54-470`
- Modify: `src/crowd_entry/runtime.rs:620-665`
- Test: `src/crowd_entry/runtime.rs`
- Test: `src/crowd_entry/monte_carlo_input.rs`

**Step 1: Write failing runtime tests**

Extract a small testable helper for snapshot ingestion and input construction.
The tests must prove:

```rust
#[test]
fn repeated_two_second_snapshots_reach_monte_carlo_readiness() {
    // Feed five overlapping snapshots containing fewer than 20 trades each.
    // The final reservoir snapshot has at least 20 unique bilateral trades.
    // build_monte_carlo_input returns no trade-history blockers.
}

#[test]
fn execution_grade_pause_does_not_clear_accumulated_trades() {
    // Accumulate trades, process one non-execution-grade observation, recover,
    // and assert the same valid IDs remain available.
}

#[test]
fn a_frozen_window_never_invokes_the_simulator_again() {
    // Count closure invocations while feeding later resonance/conflict batches
    // in the same window; assert one simulation and one registration.
}
```

Also assert that the new audit recorder receives the same immutable input used
to produce the frozen estimate.

**Step 2: Run focused tests and verify failure**

Run:

```bash
cargo test --lib crowd_entry::runtime::tests -- --nocapture
cargo test --lib crowd_entry::monte_carlo_input::tests -- --nocapture
```

Expected: new tests FAIL because runtime still passes the current snapshot slice
directly to `build_monte_carlo_input`.

**Step 3: Add reservoir ownership to `RuntimeState`**

Add:

```rust
trade_reservoir: TradeReservoir,
input_audit_recorder: MonteCarloInputAuditRecorder,
```

Open the audit recorder from the isolated output layout during startup.

At the very beginning of `process_snapshot`, convert `recent_agg_trades` once:

```rust
let snapshot_trades = monte_carlo_trades(&snapshot);
let reservoir_snapshot = self
    .trade_reservoir
    .observe(observed_at_ms, snapshot_trades.clone());
```

Pass `snapshot_trades` to settlement observation as today. Perform reservoir
ingestion before returning for `!execution_grade`, so degradation does not erase
or prevent valid accumulation.

Change `monte_carlo_observation` to accept the frozen trade vector explicitly:

```rust
fn monte_carlo_observation(
    snapshot: &LiquidityApiSnapshotV1,
    primary: &ContractCandidate,
    recent_trades: Vec<MonteCarloTradeV1>,
) -> MonteCarloInputObservationV1
```

Pass `reservoir_snapshot.trades.clone()`, never
`snapshot.snapshot.recent_agg_trades`, into the Monte Carlo input.

Capture the successful `MonteCarloInputV1` and diagnostics inside the simulation
closure. On `ContractBookUpdate::Registered`, append the input-audit row before
the probability rows. If audit persistence fails, propagate the error and do not
print a frozen card.

Preserve the existing `ContractBook`, stable contract ID, resonance/conflict
retention, fixed target, and two-axis path context.

**Step 4: Run focused tests**

Run both commands from Step 2.

Expected: PASS.

**Step 5: Commit**

```bash
git add src/crowd_entry/runtime.rs src/crowd_entry/monte_carlo_input.rs
git commit -m "fix: build Crowd Entry simulation from accumulated trades"
```

### Task 5: Show numeric readiness and simulated crowd probabilities

**Files:**

- Modify: `src/crowd_entry/display.rs:28-350`
- Modify: `src/crowd_entry/display.rs:1219-1450`
- Modify: `src/crowd_entry/runtime.rs`
- Test: `src/crowd_entry/display.rs`
- Test: `src/crowd_entry/runtime.rs`

**Step 1: Write failing display and transition tests**

Require exact numeric output:

```rust
assert_eq!(
    format_monte_carlo_warmup_line(&progress),
    "[预热] 成交 14/20 · 残差 13/19 · 主动买 8 · 主动卖 6 · 历史 7.4s · 盘口完整"
);
```

Require the frozen card to use the Monte Carlo crowd distribution rather than
the raw intent scores:

```rust
let card = format_contract_card("BTCUSDT", &registered, 1_500_000, 0.57);
assert!(card.contains(
    "│ 散户方向概率   多21.9% / 空39.6% / 未激活38.4% · 模拟未校准"
));
assert!(!card.contains("原始触发证据"));
assert!(!card.contains("分数，非概率"));
```

Add direct helper tests proving that an absent, non-finite, out-of-range, or
non-normalized triple returns `None` and therefore cannot render a placeholder
probability. Keep the event-contract `UP/DOWN` probability assertion on its
separate existing line.

Test a `WarmupLogGate` with these rules:

- first warm-up observation emits;
- an unchanged observation before five seconds is silent;
- alternating missing-side blocker strings alone do not force output;
- changed concrete counts after five seconds emit;
- execution-grade pause and recovery emit once per transition;
- ready clears warm-up state without printing a placeholder probability.

**Step 2: Run tests and verify failure**

Run:

```bash
cargo test --lib crowd_entry::display::tests -- --nocapture
cargo test --lib crowd_entry::runtime::tests -- --nocapture
```

Expected: FAIL because the numeric formatter and log gate do not exist and the
frozen card still displays raw long/short scores.

**Step 3: Implement progress formatting and throttling**

Define a display-only view:

```rust
pub struct MonteCarloWarmupDisplayV1 {
    pub trade_count: usize,
    pub required_trade_count: usize,
    pub residual_count: usize,
    pub required_residual_count: usize,
    pub aggressive_buy_count: usize,
    pub aggressive_sell_count: usize,
    pub history_span_ms: i64,
    pub execution_grade: bool,
}
```

`format_monte_carlo_warmup_line` only formats this view. It must not evaluate
readiness.

Add a display-only helper:

```rust
fn crowd_direction_probability_line(
    estimate: &MonteCarloEstimateV1,
) -> Option<String> {
    let long = estimate.p_crowd_long?;
    let short = estimate.p_crowd_short?;
    let inactive = estimate.p_inactive?;
    let values = [long, short, inactive];
    if values.iter().any(|value| !value.is_finite() || !(0.0..=1.0).contains(value))
        || (values.iter().sum::<f64>() - 1.0).abs() > 1e-6
    {
        return None;
    }
    Some(format!(
        "│ 散户方向概率   多{:.1}% / 空{:.1}% / 未激活{:.1}% · 模拟未校准",
        long * 100.0,
        short * 100.0,
        inactive * 100.0,
    ))
}
```

In the frozen contract card, remove
`原始触发证据 多X/空Y（分数，非概率）` and insert only the validated helper
output. Do not normalize `long_score` and `short_score`, and do not use `p_up` or
`p_down` for this line. Raw intent scores remain unchanged in
`forecasts_v3.csv` and input audit data for future calibration.

Replace `last_monte_carlo_blockers` and `format_not_ready_line` runtime emission
with a gate that compares a normalized progress fingerprint and enforces a
five-second minimum interval. Keep blockers in the audit/input data, not as
repeated terminal prose.

The frozen contract card must show retained trade count, bilateral counts,
history span, path count, valid count, seed, the validated long/short/inactive
crowd distribution, and the separate UP/DOWN probability and confidence
interval. Extend its display input rather than letting display code inspect the
reservoir.

**Step 4: Run focused tests**

Run both commands from Step 2.

Expected: PASS.

**Step 5: Commit**

```bash
git add src/crowd_entry/display.rs src/crowd_entry/runtime.rs
git commit -m "fix: show simulated Crowd Entry probabilities"
```

### Task 6: Restore frozen path tracking after restart

**Files:**

- Modify: `src/crowd_entry/settlement.rs:983-1050`
- Modify: `src/crowd_entry/runtime.rs:108-160`
- Modify: `src/crowd_entry/runtime.rs:565-625`
- Test: `src/crowd_entry/settlement.rs`
- Test: `src/crowd_entry/runtime.rs`

**Step 1: Write failing restart tests**

Test the full identity behavior using a temporary isolated database:

```rust
#[test]
fn pending_monte_carlo_payloads_survive_runtime_reopen() {
    // Open settlement runtime, register one frozen contract, drop it, reopen,
    // load pending payloads, and assert the same contract ID, target, seed,
    // entry zone and adverse zone are present exactly once.
}

#[test]
fn restored_current_window_skips_resimulation_and_resumes_path_tracking() {
    // Seed forecast CSV + SQLite, create RuntimeState, restore the payload,
    // process a same-window snapshot, and assert zero simulation calls and one
    // path display registration.
}
```

**Step 2: Run tests and verify failure**

Run:

```bash
cargo test --lib crowd_entry::settlement::tests -- --nocapture
cargo test --lib crowd_entry::runtime::tests -- --nocapture
```

Expected: FAIL because pending Monte Carlo payloads are not exposed to Crowd
Entry runtime startup.

**Step 3: Add a narrow restore API**

Add to `CrowdEntryMonteCarloSettlementRuntime`:

```rust
pub fn pending_payloads(
    &self,
) -> anyhow::Result<Vec<CrowdEntryMonteCarloSettlementPayload>> {
    self.kernel
        .store()
        .nonterminal_tasks()?
        .into_iter()
        .filter(|task| task.payload_version == MONTE_CARLO_PAYLOAD_VERSION)
        .map(|task| serde_json::from_value(task.payload_json).map_err(Into::into))
        .collect()
}
```

The method must also validate the Crowd Entry lane and payload identity before
returning data.

During runtime startup, load pending payloads whose targets have not expired.
Register their frozen path geometry directly in `CrowdPathDisplayBook` from
`payload.monte_carlo.crowd_path`. The existing forecast recorder's
`contains_window` guard remains the no-resimulation source of truth; do not
reconstruct mutable strategy candidates from CSV.

Restoration must not print a second frozen card or append another probability
row.

**Step 4: Run focused tests**

Run both commands from Step 2.

Expected: PASS.

**Step 5: Commit**

```bash
git add src/crowd_entry/settlement.rs src/crowd_entry/runtime.rs
git commit -m "fix: resume frozen Crowd Entry paths after restart"
```

### Task 7: Make first Ctrl-C shutdown explicit and bounded

**Files:**

- Modify: `src/crowd_entry/runtime.rs:90-165`
- Modify: `src/crowd_entry/display.rs:1219-1235`
- Test: `src/crowd_entry/runtime.rs`
- Test: `src/crowd_entry/display.rs`

**Step 1: Write failing shutdown tests**

Extract a helper accepting the two internal Tokio task handles. Test that two
pending tasks are aborted and joined under two seconds after one shutdown call.
Also test the exact three lines:

```text
[退出] 停止接收 Crowd Entry 快照
[退出] 刷新 Crowd Entry CSV/SQLite
[完成] Crowd Entry 已退出
```

Do not introduce signal handling for shared PIDs.

**Step 2: Run tests and verify failure**

Run:

```bash
cargo test --lib crowd_entry::runtime::tests -- --nocapture
cargo test --lib crowd_entry::display::tests -- --nocapture
```

Expected: FAIL because shutdown currently aborts tasks inline and provides only
one generic display line.

**Step 3: Implement bounded local shutdown**

Create an async helper that:

1. aborts only `event_task` and `oi_task`;
2. awaits both aborted handles inside `tokio::time::timeout(Duration::from_secs(2), ...)`;
3. drops runtime-owned recorders/SQLite by returning from `run`;
4. never sends a Unix signal or inspects a PID.

All CSV appends and SQLite transactions are already synchronous/committed at
write time; do not add a child flusher process.

Use the same helper for Ctrl-C during initial health waiting and during the main
loop where applicable. One Ctrl-C must be sufficient.

**Step 4: Run focused tests**

Run both commands from Step 2.

Expected: PASS.

**Step 5: Commit**

```bash
git add src/crowd_entry/runtime.rs src/crowd_entry/display.rs
git commit -m "fix: bound Crowd Entry shutdown on first signal"
```

### Task 8: Run integration and full regression verification

**Files:**

- Modify only if a verification failure reveals an in-scope defect.

**Step 1: Run all focused Crowd Entry tests**

```bash
cargo test --lib crowd_entry -- --nocapture
```

Expected: PASS.

**Step 2: Verify the CLI remains isolated and available**

```bash
cargo run --quiet -- crowd-entry-forecast --help
```

Expected: exit 0 and show `--config`, `--liquidity-url`, and `--output-dir`.
This command must not connect to or stop a service.

**Step 3: Verify formatting**

```bash
cargo fmt --check
```

Expected: PASS with no diff.

**Step 4: Run the complete test suite**

```bash
cargo test
```

Expected: PASS.

**Step 5: Inspect scope and shared-service isolation**

```bash
git diff --check HEAD~7..HEAD
git diff --stat HEAD~7..HEAD
git diff HEAD~7..HEAD -- src/liquidity
```

Expected: the liquidity diff only restores the two-second producer contract;
there is no new shared-service feature, process, feed, or configuration change.

**Step 6: Commit any verification-only correction**

If no correction was needed, do not create an empty commit. If an in-scope fix
was required:

```bash
git add <exact corrected files>
git commit -m "test: harden Crowd Entry input reservoir"
```

## Manual Run After Implementation

Do not execute this during automated verification if the user's existing
liquidity service or terminal sessions must remain untouched. The user can run:

```bash
cd /private/tmp/trading-system-crowd-path-monte-carlo
cargo build --release
./target/release/trading_system crowd-entry-forecast \
  --config /Users/dongqing/trading_system/config.yaml \
  --liquidity-url http://127.0.0.1:8787/v1/liquidity/snapshot \
  --output-dir /Users/dongqing/trading_system/logs/crowd_entry_path_mc_v3
```

Expected startup progression:

```text
[预热] 成交 .../20 · 残差 .../19 · 主动买 ... · 主动卖 ...
```

followed once by a frozen ten-minute card. Existing strategy terminals continue
running unchanged.
