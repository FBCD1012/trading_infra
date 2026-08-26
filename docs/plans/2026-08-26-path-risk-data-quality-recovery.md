# Path Risk Data Quality Recovery Implementation Plan

> **For Claude:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task.

**Goal:** Restore continuous Path Risk M2/M3 feature production and make Compact Depth safe across same-hour process restarts without changing model mathematics or persisted schemas.

**Architecture:** Keep open-hour compact data in durable staging and publish only closed hours. Refresh Binance 1-minute candle seeds periodically so WebSocket gaps are causally repaired before Path Risk computes M0. Isolate and audit existing damaged runtime artifacts before removing rebuildable temporary files.

**Tech Stack:** Rust 2024 workspace, Tokio, Axum health API, Binance REST/WebSocket, CSV/gzip/JSON persistence, shell launcher integration tests.

---

### Task 1: Make Compact Depth shutdown restart-safe

**Files:**
- Modify: `crates/trading-infra/src/depth_compact_archive/writer.rs`
- Modify: `crates/trading-infra/src/depth_compact_archive.rs`
- Modify: `crates/trading-infra/src/depth_tape_recorder.rs`

**Step 1: Write the failing tests**

Add tests that use the current UTC hour:

```rust
#[test]
fn shutdown_keeps_current_hour_as_staging() {
    let mut writer = DepthCompactArchiveWriter::open(&root, "BTCUSDT", 7).unwrap();
    writer.append(row(current_hour + 1_000)).unwrap();
    assert_eq!(writer.shutdown().unwrap(), None);
    assert!(staging_partition_path(&root, current_hour).exists());
    let (gzip, manifest) = final_partition_paths(&root, current_hour);
    assert!(!gzip.exists());
    assert!(!manifest.exists());
}

#[test]
fn same_hour_restart_preserves_rows_until_next_hour() {
    // First writer leaves one staged row, second writer appends another row,
    // and the first row of the next hour publishes both prior rows exactly once.
}
```

Update the recorder shutdown test to expect current-hour staging rather than a premature final partition.

**Step 2: Run tests and verify RED**

Run:

```bash
cargo test -p trading-infra depth_compact_archive -- --nocapture
cargo test -p trading-infra compact_archive_is_written_on_graceful_shutdown_without_changing_raw_tapes -- --nocapture
```

Expected: tests fail because `shutdown()` currently publishes the open hour.

**Step 3: Implement the minimal lifecycle change**

Add a closed-hour guard:

```rust
fn finalize_active_if_closed(&mut self, now_ms: i64) -> anyhow::Result<Option<...>> {
    if self.active.as_ref().is_some_and(|active| active.hour_start_ms + HOUR_MS > now_ms) {
        self.active.take(); // durable staging remains on disk
        return Ok(None);
    }
    self.finalize_active()
}
```

Use it from shutdown; keep cross-hour `append` publication unchanged.

**Step 4: Verify GREEN**

Run the two focused commands above and `cargo test -p trading-infra depth_tape_recorder`.

**Step 5: Commit**

```bash
git add crates/trading-infra/src/depth_compact_archive.rs crates/trading-infra/src/depth_compact_archive/writer.rs crates/trading-infra/src/depth_tape_recorder.rs
git commit -m "fix(infra): keep open compact hour restartable"
```

### Task 2: Prevent conflict retry loops and temporary-file leaks

**Files:**
- Modify: `crates/trading-infra/src/depth_compact_archive.rs`
- Modify: `crates/trading-infra/src/depth_compact_archive/writer.rs`
- Modify: `crates/trading-infra/src/depth_tape_recorder.rs`

**Step 1: Write failing tests**

Create an existing final partition and a different staging partition for the same closed hour. Assert:

```rust
let error = writer.append(next_hour_row).unwrap_err();
assert!(error.to_string().contains("immutable compact partition conflict"));
assert_eq!(temporary_publish_files(&root), Vec::<PathBuf>::new());

writer.abandon_conflicted_active()?;
assert!(writer.append(later_hour_row).is_ok());
```

At the recorder level, verify only one isolated conflict is counted and later-hour compact seconds continue to be written.

**Step 2: Verify RED**

Run `cargo test -p trading-infra compact_conflict -- --nocapture`.

Expected: temporary gzip remains and the writer stays pinned to the conflicted hour.

**Step 3: Implement minimal fault isolation**

- Wrap publish temp paths in cleanup-on-drop guards, disarmed only after successful rename.
- On an immutable conflict, move the staging file to a timestamped conflict path under the same partition directory and clear `active`.
- Return a typed/recognizable conflict error so the recorder increments SLO once while allowing the next append to open its own hour.
- Do not overwrite or delete the existing verified final partition.

**Step 4: Verify GREEN**

Run focused tests and `cargo test -p trading-infra`.

**Step 5: Commit**

```bash
git add crates/trading-infra/src/depth_compact_archive.rs crates/trading-infra/src/depth_compact_archive/writer.rs crates/trading-infra/src/depth_tape_recorder.rs
git commit -m "fix(infra): isolate compact partition conflicts"
```

### Task 3: Periodically repair closed-candle history

**Files:**
- Modify: `crates/trading-runtime/src/liquidity_driver.rs`
- Modify: `crates/trading-runtime/src/liquidity_ingest.rs`
- Modify: `crates/trading-runtime/src/liquidity/engine/tests.rs`
- Modify: `crates/trading-runtime/src/liquidity_http.rs`
- Modify: `crates/trading-runtime/src/liquidity_health.rs` or the current health contract owner discovered by `rg`

**Step 1: Write failing tests**

Add tests for causal gap inspection and merge behavior:

```rust
#[test]
fn closed_candle_quality_detects_stale_tail_and_internal_minute_gap() { ... }

#[test]
fn refreshed_seed_repairs_gap_without_overwriting_newer_live_candle() { ... }
```

Add a health-contract test expecting closed-kline age, 10-minute gap count, seed-in-flight state and last refresh result.

**Step 2: Verify RED**

Run:

```bash
cargo test -p trading-runtime closed_candle_quality -- --nocapture
cargo test -p trading-runtime liquidity_health -- --nocapture
```

Expected: missing quality helper and missing health fields.

**Step 3: Implement periodic asynchronous reseeding**

- Keep the existing initial retry loop.
- After a successful seed, reset failures, publish the seed, wait 60 seconds and refresh again.
- Preserve single-flight behavior through the existing single producer task/channel.
- Filter future/unclosed candles before merge and retain live candles by `close_time` deduplication.
- Track seed in-flight, last success, last error and candle continuity in driver state exposed by health.
- Never substitute aggTrade volatility for M0.

**Step 4: Verify GREEN**

Run focused tests, then `cargo test -p trading-runtime liquidity`.

**Step 5: Commit**

```bash
git add crates/trading-runtime/src/liquidity_driver.rs crates/trading-runtime/src/liquidity_ingest.rs crates/trading-runtime/src/liquidity/engine/tests.rs crates/trading-runtime/src/liquidity_http.rs crates/trading-runtime/src/liquidity_health.rs
git commit -m "fix(runtime): reseed stale futures candles"
```

### Task 4: Recover on-disk artifacts and restart the minimal pipeline

**Files:**
- Create: `artifacts/runtime_resets/<timestamp>-path-risk-data-quality/` at runtime only
- Preserve: `logs/path_risk_v2_feature_tape_v1.csv`
- Preserve: `logs/path_risk_v2_settlement_tape_v1.csv`

**Step 1: Stop only the Path Risk launcher tree**

Resolve exact PIDs with `ps`; send TERM to launcher ownership root and verify port 8787 is no longer listening.

**Step 2: Validate and archive the conflicting partition**

- Verify the existing gzip/manifest with the project reader.
- Parse the staging file and audit row ordering, schema and hour bounds.
- Copy final, manifest and staging to the runtime-reset recovery directory and record SHA-256 hashes.

**Step 3: Remove rebuildable leaked temp files**

Enumerate only `.compact-*.tmp` beneath the exact compact root, record count and bytes, then delete those explicit files. Do not delete final, manifest, staging, feature tape, settlement tape or model artifacts.

**Step 4: Build and restart**

Run:

```bash
cargo build --release -p trading_system -p trading-research
bash scripts/start_path_risk_v2_live_oos.sh
```

**Step 5: Real-time verification**

- Health shows fresh depth, aggTrade, bookTicker and closed K-line state.
- No new `immutable compact partition conflict` or leaked `.tmp` files.
- Observe at least two M2/M3 due phases: accepted feature rows and new OOS predictions increase.
- Observe a cross-hour compact publication or use a bounded deterministic smoke fixture if an hour boundary is not practical.

**Step 6: Workspace verification and commit operational notes**

Run:

```bash
cargo fmt --check
cargo check --workspace --all-targets
cargo test --workspace --all-targets
git status --short
```

Record the recovery directory, removed temp count/bytes, prediction counter delta and remaining blockers in the handoff. Do not commit runtime datasets or recovery artifacts.
