# Liquidity Vacuum Regions Implementation Plan

> **For Claude:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task.

**Goal:** Preserve full-depth liquidity vacuums as deterministic regions while preventing abnormal gaps from fragmenting the primary cumulative-liquidity topology.

**Architecture:** Keep cumulative-notional segments as the stable primary topology. Detect gaps with rolling local distributions, merge adjacent abnormal gaps into `LiquidityVacuumRegionV1`, and expose/store those regions through additive compatible protocol fields.

**Tech Stack:** Rust, serde JSON, deterministic topology math, Cargo tests, compact topology persistence.

---

### Task 1: Lock the fragmentation regression

**Files:**
- Modify: `crates/trading-runtime/src/liquidity_wall_v2/topology.rs`

1. Add `sparse_tail_forms_vacuum_regions_without_fragmenting_primary_segments` using a dense near book and a long sparse tail.
2. Assert primary segments are bounded by cumulative-share boundaries plus coverage end, the tail becomes a small number of vacuum regions, and new segments have no `LiquidityGap` reason.
3. Run `cargo test -p trading-runtime liquidity_wall_v2::topology::tests::sparse_tail_forms_vacuum_regions_without_fragmenting_primary_segments -- --exact` and verify the expected failure.
4. Commit with `test: lock liquidity vacuum fragmentation regression`.

### Task 2: Add the vacuum protocol contract

**Files:**
- Modify: `crates/trading-core/src/liquidity_wall_v2.rs`
- Modify: `crates/trading-core/tests/liquidity_wall_v2_contract.rs`

1. Add failing serde tests for full `LiquidityVacuumRegionV1` round trip and legacy snapshots without the new field.
2. Run `cargo test -p trading-core --test liquidity_wall_v2_contract` and verify RED.
3. Add the region type and `#[serde(default)] vacuum_regions` without changing existing fields or enum variants.
4. Run the same test and verify GREEN.
5. Commit with `feat: add liquidity vacuum region contract`.

### Task 3: Implement local detection and deterministic merging

**Files:**
- Modify: `crates/trading-runtime/src/liquidity_wall_v2/topology.rs`

1. Add failing tests for an isolated extreme gap, adjacent abnormal gaps, two regions separated by restored density, insufficient local peers, bid/ask symmetry, and repeated deterministic output.
2. Run `cargo test -p trading-runtime liquidity_wall_v2::topology::tests` and verify RED.
3. Implement local-window median/Q95 thresholds and local-Q75 region merging, reusing `local_peer_levels`, `gap_median_multiplier`, and `gap_quantile`.
4. Stop inserting new gap entries into primary segment boundaries while retaining historical enum support.
5. Run the focused suite and verify GREEN.
6. Commit with `fix: represent liquidity gaps as vacuum regions`.

### Task 4: Wire the engine and API

**Files:**
- Modify: `crates/trading-runtime/src/liquidity_wall_v2/engine.rs`
- Modify: `crates/trading-runtime/tests/liquidity_wall_v2_display.rs`
- Modify: `tests/ten_minute_joint_wall_collection.rs`

1. Add failing tests that engine snapshots expose regions, display remains bounded, and joint wall tapes do not embed full topology.
2. Run `cargo test -p trading-runtime --test liquidity_wall_v2_display` and `cargo test --test ten_minute_joint_wall_collection`; verify RED.
3. Populate regions from both sides without changing candidate construction or lifecycle inputs.
4. Add only compact optional vacuum summaries to joint collection; do not change probability inputs.
5. Re-run tests and verify GREEN.
6. Commit with `feat: expose liquidity vacuum regions`.

### Task 5: Extend compact persistence compatibly

**Files:**
- Modify: `crates/trading-infra/src/liquidity_wall_topology_v2.rs`
- Modify: adjacent tests in the same file

1. Add failing tests for region round trip, old frames loading with an empty region list, truncated region blocks being rejected safely, and deterministic encoding.
2. Run `cargo test -p trading-infra liquidity_wall_topology_v2::tests` and verify RED.
3. Add a versioned optional vacuum block or parallel record; retain V1/V2 segment decoding exactly and do not rewrite history.
4. Re-run tests and verify GREEN.
5. Commit with `feat: persist liquidity vacuum regions`.

### Task 6: Verify regressions and performance

**Files:**
- Modify fixtures/tests only when additive golden fields require it.

1. Run focused suites:
   - `cargo test -p trading-core --test liquidity_wall_v2_contract`
   - `cargo test -p trading-runtime liquidity_wall_v2::`
   - `cargo test -p trading-infra liquidity_wall_topology_v2::tests`
   - `cargo test --test ten_minute_joint_wall_collection`
2. Run `cargo fmt --check`.
3. Run `cargo check --workspace --all-targets`.
4. Run `cargo test --workspace --all-targets`.
5. Replay existing 1000-level fixtures and verify deterministic regions, bounded primary segments, and P95/P99 processing targets.
6. Commit any required golden fixtures with `test: verify liquidity vacuum regions end to end`.

### Task 7: Research-only dry run

1. Build release binaries with `cargo build --release --workspace`.
2. Start the canonical research-only joint pipeline; do not enable trading.
3. Observe at least 12 complete windows.
4. Require fresh depth/bookTicker/aggTrade, continuous sequences, nonzero persistence, bounded primary segments, stable vacuum regions, no duplicate lifecycle events, and unchanged joint probability outputs for identical pricing/path inputs.
5. Record the audit result. Live promotion remains separately authorized.

