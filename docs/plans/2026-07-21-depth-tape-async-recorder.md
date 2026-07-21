# Depth Tape Async Recorder Implementation Plan

> **For Claude:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task.

**Goal:** Move depth delta and behavior CSV writes off the liquidity event loop and protect local schema archives from accidental Git commits.

**Architecture:** A liquidity-owned bounded recorder accepts already-computed row vectors with `try_send`. A dedicated worker batches and persists rows through the existing locked CSV writers while reporting queue and write loss through SLO.

**Tech Stack:** Rust, std sync channels, worker threads, existing storage locks, Cargo tests.

---

### Task 1: Protect Generated Archives

**Files:**
- Modify: `.gitignore`

1. Add `/artifacts/schema_archives/` as a generated local artifact directory.
2. Verify the current archive no longer appears in `git status`.

### Task 2: Specify Recorder Behavior

**Files:**
- Create: `src/liquidity/tape_recorder.rs`
- Modify: `src/liquidity/mod.rs`

1. Add tests for asynchronous depth/behavior persistence and shutdown draining.
2. Add a test for non-blocking queue overflow accounting.
3. Run the focused test and confirm it fails because the recorder is absent.

### Task 3: Implement The Recorder

**Files:**
- Create: `src/liquidity/tape_recorder.rs`

1. Implement a bounded sync channel and dedicated writer thread.
2. Batch messages before calling the existing CSV append functions.
3. Track queued, written, dropped, and failed rows with atomics.
4. Flush aggregated loss to the `depth_tape_recorder` SLO feed.
5. Implement explicit shutdown drain and worker join.
6. Run the focused tests until they pass.

### Task 4: Integrate The Liquidity Engine

**Files:**
- Modify: `src/liquidity/engine/mod.rs`

1. Start one recorder per liquidity watch.
2. Replace synchronous depth and behavior appends with one non-blocking submit.
3. Preserve the existing storage maintenance scheduling and active paths.
4. Add the recorder worker lifecycle to the watch task ownership.
5. Run liquidity engine and microstructure tests.

### Task 5: Full Verification

1. Run `cargo fmt --all -- --check`.
2. Run `cargo clippy --quiet --all-targets`.
3. Run `cargo test --quiet`.
4. Run `git diff --check` and inspect target-file status.
5. Confirm no strategy, schema, or sampling behavior changed.
