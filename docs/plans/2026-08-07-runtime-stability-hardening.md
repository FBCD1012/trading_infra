# Runtime Stability Hardening Implementation Plan

> **For Claude:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task.

**Goal:** Keep market-price and Poly output responsive while hardening Settlement maintenance, Binance recovery, volume-profile coverage, liquidation health, and daily/risk report persistence.

**Architecture:** Live startup performs no expensive SQLite migration or integrity scan. Settlement retention is bounded and index-gated online, while an explicit offline command owns index creation, integrity checks, checkpoints, and optional compaction. Liquidity owns seed recovery, minute-bucket aggregation, and feed health; app code only orchestrates tasks, and scripts own report scheduling.

**Tech Stack:** Rust, Tokio, rusqlite/SQLite WAL, Clap, serde, Bash, Cargo integration tests.

---

### Task 1: Make Settlement Startup and Health Scan-Free

**Files:**
- Modify: `src/settlement/schema.rs`
- Modify: `src/settlement/store.rs`
- Modify: `src/settlement/health.rs`
- Modify: `src/settlement/mod.rs`
- Test: `tests/settlement_store.rs`

**Step 1: Write the failing startup regression tests**

Add tests that create a schema-v2 database without maintenance indexes, open it through `SqliteSettlementStore`, and assert that opening does not create any index. Add a health test asserting unavailable expensive counts are represented as unknown/deferred instead of executing `COUNT(*)` against `settlement_results`.

The intended API is an explicit cheap-health result, for example:

```rust
assert_eq!(health.unacknowledged, None);
assert_eq!(health.statistics_status, "deferred_missing_index");
```

**Step 2: Run the focused tests and verify RED**

Run:

```bash
cargo test --test settlement_store opening_existing_v2_database_does_not_build_maintenance_indexes -- --exact
cargo test --test settlement_store health_defers_unindexed_result_counts -- --exact
```

Expected: FAIL because `schema::initialize` currently creates an index during every existing-database open and health counts are not optional.

**Step 3: Implement the minimal scan-free startup behavior**

- Keep all required indexes in the transaction used to create a brand-new database.
- Remove idempotent `CREATE INDEX` statements from the existing-database startup path.
- Add a cheap `sqlite_master` capability check.
- Return `None` plus a diagnostic reason for a count whose required index is absent.
- Preserve indexed pending/overdue task counts.

Do not run `quick_check`, `ANALYZE`, `VACUUM`, or a fallback full-table count from `open`, `diagnostics`, or startup health.

**Step 4: Run focused tests and verify GREEN**

Run:

```bash
cargo test --test settlement_store opening_existing_v2_database_does_not_build_maintenance_indexes -- --exact
cargo test --test settlement_store health_defers_unindexed_result_counts -- --exact
cargo test --test settlement_store store_enables_wal_and_foreign_keys_without_running_integrity_scan -- --exact
```

Expected: PASS.

**Step 5: Commit only the Settlement startup slice**

```bash
git add src/settlement/schema.rs src/settlement/store.rs src/settlement/health.rs src/settlement/mod.rs tests/settlement_store.rs
git commit -m "fix: keep settlement startup scan free"
```

### Task 2: Add Indexed Bounded Retention and Offline Maintenance

**Files:**
- Create: `src/settlement/maintenance.rs`
- Modify: `src/settlement/mod.rs`
- Modify: `src/settlement/store.rs`
- Modify: `src/app/bootstrap.rs`
- Modify: `src/config/settlement.rs`
- Modify: `src/config.rs`
- Modify: `src/main/cli.rs`
- Modify: `src/main/dispatch.rs`
- Modify: `src/main/tests.rs`
- Test: `tests/settlement_store.rs`

**Step 1: Write failing tests for maintenance indexes and batch limits**

Add tests for these contracts:

```rust
let result = maintenance.prepare_indexes()?;
assert!(result.created.contains(&"settlement_results_acknowledged_at".into()));
assert!(result.created.contains(&"settlement_shadow_compared_at".into()));

let first = maintenance.cleanup_before(cutoff_ms, 2)?;
assert_eq!(first.tasks_deleted, 2);
let second = maintenance.cleanup_before(cutoff_ms, 2)?;
assert_eq!(second.tasks_deleted, 1);
```

Use `EXPLAIN QUERY PLAN` to assert that acknowledged-result and shadow cleanup select candidates through their time indexes. Add a lock-contention test proving a busy database returns a skipped/busy result without unbounded retry.

**Step 2: Run the tests and verify RED**

Run:

```bash
cargo test --test settlement_store maintenance_query_plan_uses_retention_indexes -- --exact
cargo test --test settlement_store cleanup_deletes_at_most_one_batch -- --exact
cargo test --test settlement_store online_cleanup_yields_when_database_is_busy -- --exact
```

Expected: FAIL because cleanup is currently unbounded and the required indexes/API do not exist.

**Step 3: Implement the maintenance module**

Add explicit index creation owned only by offline maintenance:

```sql
CREATE INDEX IF NOT EXISTS settlement_results_acknowledged_at
ON settlement_results(acknowledged_at_ms, settlement_id)
WHERE acknowledged_at_ms IS NOT NULL;

CREATE INDEX IF NOT EXISTS settlement_shadow_compared_at
ON settlement_shadow_comparisons(compared_at_ms, comparison_id);
```

Select at most `batch_size` candidate IDs ordered by the retention timestamp, delete them in one short transaction, commit, and return counts plus `more_remaining`. Online cleanup first checks for both indexes; if either is missing, return `SkippedMissingIndexes` without querying the large tables.

Add config validation requiring a positive, bounded cleanup batch size and maintenance interval.

**Step 4: Add failing CLI tests**

Test Clap parsing and dispatch behavior for:

```text
settlement-maintain --database PATH --retention-days 7 --batch-size 1000
settlement-maintain --database PATH --retention-days 7 --batch-size 1000 --compact
```

Assert that `--compact` is opt-in and maintenance refuses to proceed when an exclusive writer check fails.

**Step 5: Run CLI tests and verify RED**

Run:

```bash
cargo test settlement_maintain_cli --lib
```

Expected: FAIL because the command does not exist.

**Step 6: Implement offline command and online scheduler wiring**

The command must perform: writer/exclusive-lock preflight, index preparation, repeated batch cleanup with progress, `quick_check`, WAL checkpoint, and optional `VACUUM`. Print expected temporary disk requirements before `VACUUM`. Never remove, rename, or recreate the database file.

Update `spawn_settlement_maintenance` to execute at most the configured number of small batches per tick. Missing indexes and busy locks are concise warnings, not fatal errors.

**Step 7: Run all focused Settlement tests and verify GREEN**

Run:

```bash
cargo test --test settlement_store
cargo test settlement_maintain_cli --lib
```

Expected: PASS.

**Step 8: Commit the maintenance slice**

```bash
git add src/settlement/maintenance.rs src/settlement/mod.rs src/settlement/store.rs src/app/bootstrap.rs src/config/settlement.rs src/config.rs src/main/cli.rs src/main/dispatch.rs src/main/tests.rs tests/settlement_store.rs
git commit -m "feat: split online retention from offline settlement maintenance"
```

### Task 3: Replace Trade-Count Volume Retention with Minute Buckets

**Files:**
- Modify: `src/liquidity/monitor.rs`
- Modify: `src/liquidity/engine/mod.rs`
- Modify: `src/liquidity/engine/ingest.rs`
- Modify: `src/liquidity/engine/tests.rs`
- Modify: `src/alpha/liquidity.rs`

**Step 1: Write failing aggregation and coverage tests**

Add deterministic tests using trades across minute boundaries:

```rust
let buckets = MinuteVolumeBuckets::new(24 * 60 + 1);
// ingest same-minute and later-minute trades
assert_eq!(buckets.len(), expected_minutes);
assert_eq!(profile_1h.coverage_secs, 3_600);
assert!(profile_1h.ready);
assert!(!profile_4h.ready);
assert!(!profile_24h.ready);
```

Also assert buy/sell volume, price-bin totals, boundary rollover, out-of-order rejection/merge policy, and eviction after more than 24 hours.

**Step 2: Run focused tests and verify RED**

Run:

```bash
cargo test minute_volume_buckets --lib
cargo test long_volume_profiles_are_not_ready_during_short_warmup --lib
```

Expected: the new bucket tests FAIL because the type does not exist; the existing warmup regression remains green.

**Step 3: Implement the smallest time-based bucket structure**

Fold aggTrades into minute-keyed buckets, retain 1,441 buckets, and build each profile only from buckets inside its requested time range. Preserve actual price/volume facts and existing profile output fields. Remove the 20,000-trade capacity as the source of long-window readiness.

Do not change Alpha thresholds. Alpha continues to consume only `ready` profiles.

**Step 4: Run liquidity and Alpha tests and verify GREEN**

Run:

```bash
cargo test minute_volume_buckets --lib
cargo test long_volume_profiles_are_not_ready_during_short_warmup --lib
cargo test liquidity --lib
```

Expected: PASS.

**Step 5: Commit the volume slice without overwriting pre-existing liquidity edits**

Review the staged diff before committing because `src/liquidity/engine/ingest.rs`, `mod.rs`, and `tests.rs` contained user changes before this hardening work.

```bash
git add src/liquidity/monitor.rs src/liquidity/engine/mod.rs src/liquidity/engine/ingest.rs src/liquidity/engine/tests.rs src/alpha/liquidity.rs
git diff --cached
git commit -m "fix: retain volume profiles by time window"
```

### Task 4: Unify Binance Seed Recovery and Liquidation Timeout

**Files:**
- Create: `src/app/seed_recovery.rs`
- Modify: `src/app.rs`
- Modify: `src/app/bootstrap.rs`
- Modify: `src/liquidity/engine/mod.rs`
- Modify: `src/liquidity/engine/tests.rs`
- Modify: `src/liquidity/service/api.rs`
- Modify: `src/liquidity/service/http.rs`
- Modify: `src/liquidity/service/mod.rs`
- Modify: `src/config/strategy.rs`
- Test: `src/app/tests/helpers.rs`

**Step 1: Write failing retry-state tests**

Use a deterministic retry state engine rather than sleeping in tests:

```rust
assert_eq!(SeedRetrySchedule::delay_for_attempt(0), Duration::from_secs(1));
assert_eq!(SeedRetrySchedule::delay_for_attempt(4), Duration::from_secs(60));
assert_eq!(SeedRetrySchedule::delay_for_attempt(99), Duration::from_secs(60));
```

Add a test where the first two attempts fail and the third returns seed data; assert recovery merges it once and marks only that source ready. Cover futures 1m/5m/15m, spot, and OI as independent sources.

**Step 2: Run retry tests and verify RED**

Run:

```bash
cargo test seed_recovery --lib
```

Expected: FAIL because main bootstrap remains one-shot and no shared recovery state engine exists.

**Step 3: Implement shared recovery orchestration**

Keep initial REST attempts asynchronous and short. Spawn one recovery task per unavailable source, record attempt/error/next retry, and merge successful data through the owning buffer/state channel. The app runtime must begin even when every seed source is initially unavailable.

Reuse the same 1/5/15/30/60/60-second schedule in the liquidity engine; remove duplicated retry constants.

**Step 4: Write the failing liquidation-timeout test**

Configure a small `liquidation_ws_idle_timeout_ms`, then assert the same duration is used for health freshness and the stream idle/reconnect deadline. Assert stale liquidation does not make baseline depth/trade readiness false.

**Step 5: Run the timeout test and verify RED**

Run:

```bash
cargo test configured_liquidation_timeout_drives_health_and_reconnect --lib
```

Expected: FAIL because the websocket path currently uses a hardcoded timeout.

**Step 6: Wire the configuration through feed health and reconnect**

Pass the configured duration into the liquidation stream worker. Extend diagnostics with observed, fresh, age, and reconnect reason while keeping liquidation outside the baseline execution-grade gate.

**Step 7: Run focused runtime/liquidity tests and verify GREEN**

Run:

```bash
cargo test seed_recovery --lib
cargo test configured_liquidation_timeout_drives_health_and_reconnect --lib
cargo test liquidity --lib
```

Expected: PASS.

**Step 8: Commit the recovery slice**

```bash
git add src/app/seed_recovery.rs src/app.rs src/app/bootstrap.rs src/app/tests/helpers.rs src/liquidity/engine/mod.rs src/liquidity/engine/tests.rs src/liquidity/service/api.rs src/liquidity/service/http.rs src/liquidity/service/mod.rs src/config/strategy.rs
git commit -m "fix: recover market seeds and liquidation feeds continuously"
```

### Task 5: Persist Explicit Daily/Risk Outputs and Real Failure Context

**Files:**
- Modify: `scripts/watch_microstructure_edge.sh`
- Modify: `tests/start_services_script.rs`
- Modify: `src/main/dispatch.rs`
- Modify: `src/risk_report.rs`

**Step 1: Write a failing behavior test with a fake Cargo executable**

Create a temporary executable named `cargo`, prepend its directory to `PATH`, source the watcher in library/test mode, and invoke `write_runtime_reports`. The fake command should:

- record argv for daily and risk invocations;
- create the file passed through `--output` on success;
- emit a known stderr message and non-zero status for a selected failure.

Assert dated output paths are passed, real stderr is stored in the `.error` file, and a later successful run removes the stale failure marker.

**Step 2: Run the focused script test and verify RED**

Run:

```bash
cargo test --test start_services_script microstructure_edge_watcher_executes_reports_with_explicit_outputs_and_error_capture -- --exact
```

Expected: FAIL because the current function passes no `--output`, records only `exit=N`, and does not clear stale markers.

**Step 3: Implement report invocation and failure persistence**

Build deterministic output paths under `DAILY_REPORT_DIR` and `RISK_REPORT_DIR`. Redirect each command's stderr to a temporary file, preserve its contents in `report_failures/*.error` with timestamp/command/status, then remove the temporary file. Remove the stage's previous failure marker after success.

Keep report failure non-fatal to the core research loop.

**Step 4: Run report and script tests and verify GREEN**

Run:

```bash
bash -n scripts/watch_microstructure_edge.sh
cargo test --test start_services_script microstructure_edge_watcher_executes_reports_with_explicit_outputs_and_error_capture -- --exact
cargo test risk_report --lib
```

Expected: PASS.

**Step 5: Commit the report slice**

```bash
git add scripts/watch_microstructure_edge.sh tests/start_services_script.rs src/main/dispatch.rs src/risk_report.rs
git commit -m "fix: persist runtime reports and failure diagnostics"
```

### Task 6: Verify Startup Independence and the Full Repository

**Files:**
- Modify if required by the new assertion: `src/app/tests/helpers.rs`
- Modify if required by the new assertion: `src/main/tests.rs`
- Test: all changed test targets

**Step 1: Add an integration assertion for startup independence**

Use a deliberately locked or maintenance-index-missing Settlement database and assert the runtime reaches the market loop readiness boundary without waiting for Settlement maintenance. Do not make a live network call; inject the existing test doubles/channels at the app boundary.

**Step 2: Run the integration assertion and verify RED before any glue change**

Run:

```bash
cargo test settlement_failure_does_not_block_market_output_loop --lib
```

Expected: FAIL if orchestration still awaits Settlement maintenance; otherwise revise the test so it proves the new explicit readiness contract rather than passing trivially.

**Step 3: Make only the minimal orchestration correction needed for GREEN**

Settlement maintenance remains a detached operational task. The market-price/Poly display path must not await it or require its detailed counts.

**Step 4: Run complete verification**

Run:

```bash
cargo fmt --check
cargo test --all-targets
bash -n scripts/watch_microstructure_edge.sh
git diff --check
```

Expected: all commands succeed with no warnings introduced by this work.

**Step 5: Review scope and operational safety**

Confirm with `git diff` that no Alpha thresholds or Poly/Fair/Fusion calculation/governance files were changed. Confirm `settlement-maintain --help` describes required downtime and that no command automatically runs `--compact`.

Do not execute compaction against `logs/settlement_control_v1.sqlite3` during implementation. Before the operator runs it, report free disk space, estimated temporary disk need, database/WAL sizes, and the required service-stop procedure.

**Step 6: Commit final integration adjustments**

```bash
git add src/app/tests/helpers.rs src/main/tests.rs
git commit -m "test: verify runtime maintenance isolation"
```
