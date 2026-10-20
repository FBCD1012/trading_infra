# Bounded Same-Wall Process Evidence Implementation Plan

> **For Claude:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task.

**Goal:** Remove the 65,536-observation whole-window retention failure without weakening quality, causality or replay checks.

**Architecture:** Keep the existing research-only sidecar, FIFO worker, parent context/depth/settlement and feature protocol. Buffer bounded chunks, seal and atomically publish each on the existing storage worker; publish the window manifest last. Replay one chunk at a time using bounded per-wall lifecycle accumulators. Read old inline records unchanged, and reject interrupted or corrupt new windows explicitly.

**Tech Stack:** Rust, existing atomic file storage, SHA-256 record seals, existing sampled lifecycle projection and worker.

## Approved scope / safety

- User chose A. No rolling labels, retraining, inference or live restart; T0+10m unchanged.
- A improves same-wall process evidence; it does not promise higher counts for the independent 108/96 trade/radius chains.
- Current source depends on uncommitted/untracked work in this checkout. Existing attached worktrees lack those dependencies. Preserve current changes and use narrowly scoped edits here; no staging unrelated files, commit, merge or push.
- Preserve all old samples. New storage has an explicit `wall_process_chunks.v1` discriminator, while logical evidence/pair schemas remain compatible. Old readers fail closed on new chunked records.
- Chunk bounds: 128 frames, 4,096 wall observations, 4 MiB encoded frame content; an indivisible frame has an explicit 4 MiB maximum. Window frame limit remains 2,048. Bound total chunk bytes and chunk count, tracked identities and episode output separately. Genuine exhaustion remains explicit, never silent truncation into valid data.
- Shutdown flushes a partial chunk on the storage worker, not on inference. Restart verifies durable chunks and records the interrupted window as rejected; it never invents missing receipt coverage.

## Task 1 — Failing tests and streaming lifecycle parity

Files: `crates/trading-research/tests/wall_process_chunks.rs`, `src/dynamic_wall_lifecycle.rs`, `src/wall_process_collection.rs`, collection helper modules.

1. Add a 901-frame, 100-wall fixture (>65,536 observations), with receipts every 200 ms through M3. Assert usable evidence, all observations retained, replay equality and bounded chunk sizes. Run and record the old-code failure.
2. Add streamed-vs-existing projection comparisons covering terminal observations, pending attribution, missing wall, resets, stale/identity/value/sequence failures and refill interval counts.
3. Extract the shared lifecycle final arithmetic and implement a bounded first/last/count/refill accumulator preserving validation and aggregate ordering. Keep the existing public batch projector as the legacy oracle.
4. Run focused lifecycle and process tests before storage integration.

## Task 2 — Chunk writer and verified sequential replay

Files: `src/wall_process_collection.rs`, new collection storage/projector submodules, `src/wall_process_worker.rs`.

1. Introduce sealed sequential chunks with window identity, counts and receipt bounds; immutable manifest binds ordered chunk hashes and totals.
2. Keep small records inline for compatibility. Flush before buffer limits, before final manifest, and on ordered worker shutdown. Never merge or drop frames.
3. Verify seals, counts, IDs, sequence, missing/extra/reordered chunks and file limits on reopen, including rejected windows. Perform projection incrementally rather than collecting the window's frames.
4. Add interruption tests: published chunks without manifest, missing/corrupt chunk, corrupt manifest, storage failure, true receipt gaps. Reject interrupted coverage while preserving existing bytes and allowing the next prospective window.
5. Keep parent pairing hashes/identity unchanged; do not rewrite old evidence.

## Task 3 — Verification and handoff

1. Run `cargo test -p trading-research --test wall_process_chunks --test wall_process_collection --test wall_process_boundaries` with two build jobs and debug/incremental disabled.
2. Run affected lifecycle/continuous/progress/worker tests, scoped formatting, workspace all-target check and workspace tests. Record unrelated baseline failures separately; do not bypass architecture tests.
3. Perform read-only real-evidence replay into isolated test output; rejected historical records must never be relabeled or rewritten. Compare reconstructed frame content and synchronous/worker manifests.
4. Request independent code review per the review skill, resolve important findings, and save a report under `artifacts/verification/process_chunks_20261010/`.
5. Build only the affected release collector after verification. Do not replace running processes or claim live yield improved before a later live run.

## Acceptance

- A healthy high-wall-count 180-second window no longer fails at 65,536 observations.
- Every persisted frame is replayable in order; same inputs produce identical logical features.
- Memory no longer scales with all window observations; explicit chunk, identity and output bounds remain.
- Missing/corrupt/incomplete evidence never becomes a valid feature or pair.
- Old evidence, parent samples, models and current collection remain untouched.

## Verification outcome — 2026-10-10

- Implementation and scoped verification completed: 78 focused tests plus one explicit real-evidence replay passed. The 90,100-observation regression exceeds the former whole-window limit and preserves all frames.
- Scoped formatting, workspace all-target compilation, release collector build and existing output-mode preflight passed. Independent review findings were resolved.
- Whole-workspace tests are **not all green**: two architecture checks outside the changed files still fail; a subsequent no-fail-fast run was stopped after slow archive tests. Details and exact limitations are in [verification.json](../../artifacts/verification/process_chunks_20261010/verification.json).
- Original 641-frame historical evidence is byte-identical. Its missing tail was not fabricated and its rejection was not promoted.
- No current collector was restarted, no model changed, and no commit/merge/push performed. Live eligibility improvements remain to be measured after an operator-controlled restart.
