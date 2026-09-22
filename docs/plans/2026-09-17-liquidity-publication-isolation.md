# Liquidity Publication Isolation Implementation Plan

> Execute the approved split in this session using test-driven development and verification-before-completion. Existing uncommitted infrastructure repairs must remain intact; no commit, push, live promotion or collector restart is part of this change.

**Goal:** An intentionally slow external publication must not block the ordered analysis worker from computing its next frame.

**Architecture:** Keep scientific state mutation ordered on the existing analysis worker. Submit owned immutable snapshots, derivation metadata and source-generation tokens to a separate bounded ordered publication worker. That worker owns previous-publication state, lifecycle projection, serialization, recorder enqueue and watch/broadcast delivery. Public CSV/JSON and watch contracts, causality and quality gates stay unchanged.

**Tech Stack:** Rust, existing bounded `OrderedAnalysisWorker`, Tokio watch/broadcast, existing asynchronous Wall recorder and compute observers.

## Approved design and constraints

User approved trying the two-worker design on 2026-09-17. Snapshot construction remains analysis-side in this first batch; persistence stats are enriched publication-side, so the analysis path does not need recorder stats locks. Source-generation admission must happen at actual publication, not only when queued. A full publication queue invalidates that source generation and is observable; it must not silently skip lifecycle transitions while claiming healthy. Reconnect resets publication comparison state, without inventing withdrawals. Shutdown drains analysis, then publication, then shared recorder. This removes publication head-of-line blocking, not a promise that the separate 143ms scientific-computation tail is fixed.

FIFO preservation applies to the publication worker and broadcast transitions, not a new guarantee of lossless archival: the pre-existing recorder remains bounded and can return `DroppedFull`. Already-admitted in-flight as-of output may drain after reset; queued obsolete output is rejected and current-readiness APIs remain generation-gated. Raw notification subscribers must not treat historical facts as readiness.

## Task 1: Demonstrate the existing blocking behavior

**Files:** `crates/trading-runtime/src/liquidity_depth_analysis_tests.rs`.

1. Add a regression test holding the real output watch read guard (simulates a blocked publisher), submit a real depth frame and wait until scientific state has advanced.
2. Submit a second analysis job and require it to progress before the read guard is released after a bounded 300ms interval. Release the guard and drain all workers even when the assertion fails.
3. Run `cargo test -p trading-runtime --lib slow_wall_publication_does_not_block_ordered_analysis -- --nocapture`; expect an assertion failure because synchronous publication blocks the analysis worker.

## Task 2: Isolate publication

**Files:** new `crates/trading-runtime/src/liquidity_wall_publication.rs`; modify `liquidity_analysis_worker.rs`, `liquidity_depth_analysis.rs`, `liquidity_driver.rs`, `lib.rs`, fixture in `liquidity_depth_analysis_tests.rs`.

1. Add generation inspection and compare-and-invalidate operations; stale generations cannot invalidate a newer generation.
2. Start a bounded ordered publication worker; pass snapshots by ownership and move projection, serialization and delivery there. Preserve actual-publication generation checks and order.
3. Share the existing recorder by `Arc`, drain the publisher before unwrapping and shutting down the recorder.
4. Remove synchronous publication and previous-publication state from `DepthAnalysisState`; migrate the driver and test fixture without changing public API signatures.
5. Run the Task 1 regression to GREEN and run affected analysis/publication tests.

## Task 3: Safety, observability and verification

**Files:** publication module tests, analysis-worker tests, existing analysis tests, `scripts/tests/test_liquidity_analysis_isolation.py`; operational note.

1. RED/GREEN tests for FIFO transitions, old queued output after reset, queue-full fail-closed behavior, panic invalidation and shutdown drain. Update the existing equality test to wait for actual publication rather than assuming compute completion is publication completion.
2. Add compute/publication event identity, queue wait and bounded-queue/failure evidence using existing observers; do not log full books or business payloads.
3. Verify `cargo fmt --all -- --check`, `cargo check --workspace --all-targets`, affected crate unit tests, architecture tests and isolation script tests; run release offline pressure alone if feasible. Preserve every failed diagnostic result.
4. Record what passed and the remaining CPU/off-CPU attribution gap. Do not infer removal of actual-market tails from synthetic tests, and do not launch formal market collection.

## Review hardening and CPU diagnostics

1. Reproduce held reader + publication queue overflow + new source-generation recovery using the actual driver failure callback. Remove callback-side output locks without removing API/behavior validity checks.
2. Abort and reap upstream/maintenance tasks on either worker startup failure; finalization must drain already-owned downstream workers/recorders even when a thread cannot spawn. Inject failures without OS resource exhaustion.
3. Add per-thread CPU time to depth analysis, topology calculation and publication diagnostics. Cross-thread and unsupported/failed reads are unavailable, not zero; these diagnostics never feed training, freshness or trading gates.
4. Document the latency boundary: depth-analysis completion means calculation + publication enqueue, not delivery. Publication latency and queue wait are separate; neither is exchange/network latency.
