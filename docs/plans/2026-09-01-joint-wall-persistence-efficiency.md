# Joint Wall Persistence Efficiency Implementation Plan

> **For Claude:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task.

**Goal:** Remove full-snapshot, full-state writes from the one-second joint-wall hot path without changing joint probability outputs, wall phase semantics, CLI output, or historical readers.

**Architecture:** Keep the recent 45-second `LiquidityApiSnapshotV2` ring only in process memory for causal M2/M3 alignment. Persist compact recovery metadata and completed aligned events only when they change; write a compact append-only snapshot summary instead of embedding the complete API snapshot in every CSV row. Keep the existing filenames and V1 reader compatibility while accepting old full-state files during recovery.

**Tech Stack:** Rust, serde/serde_json, CSV ledgers, atomic JSON persistence, Cargo integration tests.

---

### Task 1: Lock the hot-state contract with failing tests

**Files:**
- Modify: `tests/ten_minute_joint_wall_collection.rs`
- Modify: `crates/trading-research/src/ten_minute_joint_wall.rs`

1. Add a test proving a snapshot-only update does not rewrite the durable aligned-event state.
2. Add a test proving the snapshot tape row is a compact summary and remains bounded when a snapshot contains many topology segments and walls.
3. Add a recovery test proving an existing V1 state containing `recent_snapshots` still loads and aligns future events.
4. Run `cargo test --test ten_minute_joint_wall_collection` and confirm the new assertions fail for the current implementation.

### Task 2: Remove full snapshots from durable hot state

**Files:**
- Modify: `crates/trading-research/src/ten_minute_joint_wall.rs`
- Test: `tests/ten_minute_joint_wall_collection.rs`

1. Split collector memory into an in-process recent-snapshot ring and durable aligned-event state.
2. Deserialize legacy `recent_snapshots` when present, but skip serializing that field in newly written state.
3. Make snapshot ingestion update only the in-memory ring and compact append-only tape.
4. Persist aligned state only on a new aligned event or settlement transition.
5. Run the focused test and confirm it passes.
6. Commit the isolated change.

### Task 3: Compact the wall snapshot tape

**Files:**
- Modify: `crates/trading-research/src/ten_minute_joint_wall.rs`
- Test: `tests/ten_minute_joint_wall_collection.rs`

1. Define a stable compact observation containing identity, timestamp, readiness/quality, coverage, and wall/topology summaries needed for audit.
2. Stop serializing the complete `LiquidityApiSnapshotV2` into each tape row.
3. Preserve the existing tape file as historical input; append the new compact protocol only to a new versioned tape so schemas are never mixed.
4. Verify deterministic serialization and bounded row size.
5. Run the focused test and commit.

### Task 4: Stop unchanged OOS rewrites during countdown animation

**Files:**
- Modify: `crates/trading-research/src/ten_minute_joint_probability/live_shadow.rs`
- Modify: `crates/trading-research/src/bin/ten_minute_joint_probability_oos.rs`
- Test: `tests/ten_minute_joint_probability_live_shadow.rs`

1. Add a failing test proving an unchanged upstream generation produces no durable rewrite request.
2. Return a change flag from the OOS update lifecycle while still building an in-memory report for display.
3. Persist only when a prediction, settlement, identity, or actionable state changes.
4. Keep the renderer on a one-second local clock so the countdown remains animated.
5. Run focused tests and commit.

### Task 5: Verification and measured acceptance

**Files:**
- No production changes unless verification exposes a regression.

1. Run `cargo fmt --check`.
2. Run the joint-wall and joint-probability focused integration tests.
3. Run `cargo check --workspace --all-targets`.
4. Run affected startup-script tests and `bash -n` for modified launchers, if any.
5. Start a bounded research dry-run using a fresh temporary output directory.
6. Measure five seconds of tape growth, state-file modification count, CPU, prediction equality, and settlement equality.
7. Accept only if snapshot-only seconds cause no aligned-state rewrite, compact tape growth is materially lower, and fixed joint probabilities remain byte-for-byte equivalent.
