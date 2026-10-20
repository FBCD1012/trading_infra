# Depth Snapshot Handoff Race Repair

> **For Claude:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task.

**Goal:** Do not re-buffer already-reconciled depth deltas while the journaled REST task is finishing.

**Architecture:** Keep the existing single-flight request owner and separate its lifetime from snapshot admission. The ordered driver buffers only while a snapshot is still pending, then replays its buffered suffix through the unchanged depth/Wall pipeline. A successful snapshot handoff must not permit a second REST request before the old task finishes.

**Tech Stack:** Rust, Tokio channels, existing DepthResync and Raw Tape.

## Authorization and scope

User explicitly approved this narrow repair, regression tests first, no live restart, model change or weakened completeness check. Work remains in the dirty integration checkout because the existing V3/source changes are already here. Preserve all user changes and samples; no Git mutation.

## Evidence and limits

- Read-only inspection at 2026-10-05 20:42:49 Asia/Shanghai verified 50,179 complete Raw Tape records through consumed sequence 7,523,061. The active file was opened read-only; record and payload SHA-256 were verified and no tail beyond the captured consumer checkpoint was inspected. File inode/size remained compatible with an append-only read.
- Current producer `run-18db9fba82cadb10-b4e0-0`, depth generation 640, received six REST recovery snapshots from 19:51:05.306 through 19:51:08.244. Each has 1,000 bids and 1,000 asks. Last snapshot ID 11739347928560 certifies 85887.9–86154.8 at midpoint 86016.65 (14.9680/16.0608 bps). Payload SHA-256: `7a15aa4ce4db0458e98815bb79e7dfb84bef18d44f844f7f0841eceb09d24243`.
- `RecoverySnapshot` may be consumed before the REST task completion channel. Existing `in_flight || journaled_snapshot_pending` then re-buffers replay/live deltas after reconciliation. Completion returns `None` and does not drain that second buffer. This ordering needs a deterministic regression, not timing-dependent sleeps.
- The six natural snapshot attempts are consistent with repeated recovery but do not prove this race caused every attempt. No claim that it caused HTTP 418 or explains missing full-range initial state.
- No amount of this repair fabricates unknown initial depth outside the 1,000-level snapshot. 200 bps completeness remains separately blocked. Current shared REST cooldown also makes a live restart inappropriate.

## Tasks

1. Extract the driver's existing buffering predicate into `DepthResync::should_buffer_updates`, preserving behavior. Add deterministic tests in `liquidity_depth_resync.rs` holding the completion with a oneshot: snapshot first, replay and live deltas next, completion last. Assert exact applied IDs and an empty recovery buffer. Run `cargo test -p trading-runtime --lib liquidity_depth_resync::tests -j 2`; the snapshot-first test must fail on old behavior.
2. Add a successful-handoff flag reset for each request. Use it only in the buffering predicate, never in the single-flight guard. Set it only after snapshot/sequence validation succeeds. Preserve queue limits, overflow, true-gap rejection and request cancellation.
3. Cover completion-first order, direct non-journal recovery, failed reconciliation, next recovery reset, timeout and single-flight behavior. Repeat the controlled ordering on a four-thread executor as well as the current-thread executor.
4. Run targeted tests, existing Wall replay/coverage/source identity tests, workspace all-target check, targeted formatting and independent review. Build the runtime release binary but do not restart the source. Record exact verification limits and retain the existing model checksum.

## Repair and regression evidence

1. Extracted the original driver's buffering expression without changing behavior. Both deterministic snapshot-first tests failed on current-thread and four-thread Tokio executors: applied IDs were `[]` rather than `[100, 102, 103]`. The test holds the real request completion with a oneshot and exercises the actual buffer predicate, ordered replay selector and OrderBook sequence checks; there is no timing-dependent sleep.
2. Added `snapshot_reconciled`, set only after reconciliation/sequence validation succeeds and reset for each new request. `should_buffer_updates` now stops buffering after successful handoff even while the request handle remains owned. The single-flight request and cancellation lifetime remain separate.
3. Independent review caught the converse ordering: ACK first, snapshot still queued, then a refresh could launch request B before A's handoff. A second red test reproduced `started another recovery before snapshot handoff`. Added `can_start_request(pending) = !in_flight && !pending` and used it at the driver's only production recovery-start site. A pending snapshot cannot be misattributed to a new request.
4. Final focused suite: 10/10 passed, including both executor modes, ACK-first, unsuccessful handoff, repeated recovery reset, true gap/overflow, timeout and cancellation. Final runtime verification: **827 library tests passed, 7 opt-in tests ignored; 4 integration tests passed** (three Wall replay/coverage tests and one HTTP producer identity test).
5. Independent re-review after the second repair found no remaining P1/P2 within the approved scope. Targeted rustfmt and whitespace checks passed.

### Known unrelated verification failures

The architecture suite returned 166 passed / 2 failed, matching failures already documented in `2026-10-05-v3-full-dynamic-live.md`: the historical dynamic research binary lacks the required observability initialization, and repository console writes exceed the frozen migration budget (382 vs 376). These files/behaviors are outside this repair and were not changed. This is not a fully green workspace-test claim; no merge or push was performed.

### Deployment boundary

No live process has been stopped or restarted, and no market test has been substituted for regression evidence. Current source admission, model weights, initial depth coverage certificates, actual network gaps, raw samples and old OOS ledgers remain unchanged. The fixed runtime must be launched later to affect collection. This race fix does not supply unknown initial quantities outside the REST snapshot, prove that all six natural recovery requests were caused by this race, or remove the current shared REST ban.

Frozen model SHA-256 remains `5ca31bea55b13ab6dd366abde02e911f7ba0e97bdcf42b16999affe6807812c9`.

### Final build and observed process state

- After both race fixes, `cargo check --workspace --all-targets -j 2` passed and `cargo build --release --bin trading_system -j 2` passed. Runtime binary SHA-256: `454ff8f3dedabcab6ba1f4f1007baad18065b299d4bef49fdba80ad117cfb8f5`.
- Model hash, targeted formatting and whitespace checks were rechecked after the build and passed. Full-workspace tests were not run beyond the documented architecture suite and scoped Runtime suites.
- The repair sent no stop/restart signal. Final read-only inspection found prior owner PIDs 46276/46304 absent and port 8787 not listening. The source health file records observability `writer_state=STOPPED`, `writer_healthy=true`, no writer error, timestamp 2026-10-05 20:58:14 Asia/Shanghai. The exit trigger was not established. No automatic recovery or market acceptance run was performed.

## Alternatives rejected

- Clearing/aborting the request handle at snapshot handoff: could admit duplicate requests and break shutdown ownership.
- Replaying by draining again on task completion: delays already available data and creates a second delivery path.
- Increasing limits or accepting incomplete 200 bps inputs: unrelated to the identified race and invalidates model input semantics.
