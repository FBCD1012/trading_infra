# Wall Topology V2 Reliability Closure Implementation Plan

> **For Claude:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task.

**Goal:** Make compact Wall Topology persistence fault-isolated, honestly measurable, and safe at hourly publication scale.

**Architecture:** Keep the current recorder thread and immutable V2 protocol, but isolate per-record validation failures, derive storage projections only from verified manifests, and replace whole-hour in-memory publication with two streaming temporary-file passes. No wall inference or model behavior changes.

**Tech Stack:** Rust, std sync channel and filesystem APIs, serde, SHA-256, xz2, Python launcher tests, Cargo workspace tests.

---

### Task 1: Isolate malformed topology rows and expose worker health

**Files:**
- Modify: `crates/trading-infra/src/liquidity_wall_storage.rs`
- Modify: `crates/trading-core/src/liquidity_wall_v2.rs`
- Modify: `crates/trading-runtime/src/liquidity_driver.rs`
- Modify fixtures that construct `LiquidityApiSnapshotV2`

**Step 1: Write the failing test**

Add an asynchronous recorder test that queues an invalid topology followed by valid depth, topology, and lifecycle commands. Assert the worker remains alive, later rows persist, `topology_rows_rejected == 1`, and `last_error` identifies the rejected topology.

**Step 2: Run test to verify it fails**

Run: `cargo test -p trading-infra malformed_topology_does_not_stop_recorder -- --exact`

Expected: FAIL because the worker exits at `CompactWallTopologyV2::encode(...)?`.

**Step 3: Implement minimal fault isolation**

Convert topology encode errors into the match-arm result instead of propagating from `run_recorder`. Add `worker_running` and `topology_rows_rejected` statistics. Set liveness when the worker starts and clear it on all exits with a scope guard or explicit wrapper. Project these fields into snapshot and health contracts with serde defaults.

**Step 4: Run focused tests**

Run:
- `cargo test -p trading-infra liquidity_wall_storage`
- `cargo test -p trading-core --test liquidity_wall_v2_contract`
- relevant runtime wall tests

Expected: PASS.

**Step 5: Commit**

Commit message: `fix: isolate malformed wall topology rows`

### Task 2: Correct finalized-partition storage accounting

**Files:**
- Modify: `crates/trading-infra/src/liquidity_wall_storage.rs`
- Modify health/API assertions as needed

**Step 1: Write the failing test**

Construct stats with one finalized manifest and then append active unpublished rows. Assert `projected_topology_bytes_per_day` remains based on finalized rows only.

**Step 2: Run test to verify it fails**

Run: `cargo test -p trading-infra projection_uses_only_published_topology_rows -- --exact`

Expected: FAIL because the denominator currently uses all written rows.

**Step 3: Implement minimal accounting fix**

Add `topology_rows_published`. Advance published rows, logical bytes, and compressed bytes together whenever a verified manifest publishes, including shutdown. Compute projection from `topology_rows_published`. Keep `topology_rows_written` as the accepted staging count.

**Step 4: Run focused tests**

Run: `cargo test -p trading-infra liquidity_wall_storage`

Expected: PASS.

**Step 5: Commit**

Commit message: `fix: base topology projection on published rows`

### Task 3: Stream hourly compact publication

**Files:**
- Modify: `crates/trading-infra/src/liquidity_wall_storage.rs`

**Step 1: Write failing structural and stress tests**

Add tests that:

- publish and verify 3,600 realistic compact rows;
- recover an interrupted staging tail;
- prove `ActiveCompactTopologyPartitionV2` does not retain decoded hourly rows;
- enqueue supported-load commands across publication and assert `rows_dropped_full == 0`;
- assert manifest hashes, byte counts, row count, and time bounds match the streamed output.

**Step 2: Run tests to verify failure**

Run the new named tests under `cargo test -p trading-infra`.

Expected: structural test fails because `rows: Vec<CompactWallTopologyV2>` exists; supported-load test documents current publication behavior.

**Step 3: Implement staging scan iterator**

Replace the allocating `records()` path used by publication with a sequential frame scanner that validates magic, lengths, gzip payload, and checksum one record at a time. Preserve truncation recovery on open.

**Step 4: Implement two streaming publication passes**

First pass: stream validated V2 binary records into a temporary logical partition while accumulating logical SHA-256, row count, and time bounds. Second pass: stream the logical file through XZ level 9 into a temporary data file while accumulating compressed SHA-256 and bytes. Sync and rename using the existing data-before-manifest order.

**Step 5: Remove hourly decoded-row retention**

Keep only hour identity, staging handle, row count, and last observation identity needed for ordering/deduplication. On restart, derive these from the staging scan.

**Step 6: Run focused tests and benchmark**

Run:
- `cargo test -p trading-infra liquidity_wall_storage`
- 3,600-row publication stress test with captured elapsed time

Expected: PASS, zero queue drops, verified partition.

**Step 7: Commit**

Commit message: `perf: stream wall topology hourly publication`

### Task 4: Full verification and isolated runtime acceptance

**Files:**
- No production changes unless verification exposes a regression

**Step 1: Static and workspace verification**

Run:
- `cargo fmt --check`
- `cargo check --workspace --all-targets`
- `cargo test --workspace --all-targets --quiet`
- `cargo build --workspace --release`

Expected: all exit 0.

**Step 2: Isolated live acceptance**

Start the release Liquidity service with a temporary `TRADING_RUNTIME_ROOT` and port 8797. Verify wall warmup, sequence continuity, recorder liveness, no persistence error, and V2 staging growth. Stop gracefully and verify the final partition and manifest.

**Step 3: Audit storage and compatibility**

Verify XZ integrity, compressed checksum, no staging leftovers, V1/V2 loader coverage, and projected MiB/day below the configured gate. Confirm the production 8787 process was not touched.

**Step 4: Prepare integration**

Review the branch diff and commit history, then use `superpowers:finishing-a-development-branch` for local-main integration after user confirmation.
