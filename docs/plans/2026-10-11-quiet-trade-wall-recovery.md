# Quiet Trade and Wall Recovery Implementation Plan

> **For Claude:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task.

**Goal:** Correct two evidenced collection false negatives without admitting stale, disconnected or incomplete inputs.

**Architecture:** Core holds optional as-of trade input evidence using the existing transport/ingestion contract. Runtime carries it through the ordered analysis worker into the wall snapshot. Research accepts quiet trade input only with fresh matching, drained evidence. Wall recovery uses existing bounded retention, independently of current-sample freshness and attribution completeness.

**Tech Stack:** Rust, Tokio, serde, existing Raw Tape and Trace.

## Scope approved after diagnosis

The user's “修一下吧” follows the recorded transport comparison and semantic diagnosis. This supersedes the earlier diagnostics-only plan's instruction to leave the unconditional receipt-gap reset unchanged. Network-route delays remain a separate unresolved cause. No model changes, old-sample rewrites, live restart, proxy changes, deletions, or production-binary promotion.

Reuse current feature branch: dirty/untracked prerequisites are absent from attached older worktrees. Preserve them; no git reset, merge or commit. Execute in this session, single-job release test builds only.

## Task 1 — Healthy quiet trade evidence

Files: core `liquidity_wall_v2.rs`; runtime `liquidity_driver.rs`, `liquidity_depth_analysis.rs`, `liquidity_wall_v2/{engine,freshness}.rs`; research `wall_process_collection{,/source_diagnostics}.rs`; corresponding tests and snapshot fixtures.

1. Add a research regression using serialized optional evidence: old last trade, healthy connected stream, equal received/durable/consumed cursors, zero local queue, matching analysis trade ID. Expect acceptance and retain real trade age. Run it RED with `CARGO_BUILD_JOBS=1 cargo test --release -p trading-research --test wall_process_boundaries quiet_trade -- --nocapture`.
2. Add optional typed evidence with serde default. Its pure predicate requires valid schema, positive/nonfuture/fresh clocks, connection predating ingestion, no outage, and existing `caught_up(now, applied_trade_id)`. Unknown legacy evidence stays fail-closed for old trades.
3. Carry current transport evidence and queue/gap/recovery state with each depth task. Bind to the worker's actual applied trade ID, not the producer's later snapshot. Reset on sequence loss/reconnect; cached evidence expires, never restamp its observation time.
4. Reuse one research predicate for admission and diagnostics. Preserve all old fields and real ages. Test missing, stale, future, disconnected, reconnected, mismatched, backlogged, unhealthy evidence; depth/BBO/attribution gates remain intact.

## Task 2 — Bounded wall recovery

Files: runtime `liquidity_wall_v2/engine.rs` and its tests.

1. Add RED regression: warmed engine, receipt gap above 1s but within existing retention, continuously sequenced fresh recovery frame. Stale snapshots stay unavailable; recovery does not restart full warmup.
2. Infer the first stale instant from prior validated source ages, keeping the earliest already recorded stale instant. Expire retention even if no intermediate depth frame ran the stale branch. Regressed local clocks, real sequence gaps and reconnects remain hard failures. Clear gap-spanning vacuum persistence; do not loosen attribution.
3. Test retention boundary, preexisting stale interval, stale catch-up frames, long absence, time regression, sequence break and reconnect. Preserve freshness thresholds and whole-window rejection.

## Task 3 — Verify and hand off

Run targeted core/research/runtime tests, then `CARGO_BUILD_JOBS=1 cargo check --workspace --all-targets` and relevant architecture checks as resources allow. Run changed-file rustfmt checks. Record actual results and limitations in this plan; do not claim network delay or live yield fixed without a later run. Production is not restarted; changes take effect only after an explicitly requested build/start.

## Completed verification — 2026-10-11

- Both primary regressions observed RED before their fixes: healthy quiet input was `PROCESS_SOURCE_NOT_READY`; a continuous 1200 ms receipt pause restarted warmup.
- Core wall contracts: 6 passed. Runtime wall suite: 77 passed, 1 opt-in benchmark ignored. Ordered analysis: 17 passed, 1 opt-in benchmark ignored. Feed observability: 13 passed.
- Research process boundaries: 10 passed (including negative proof matrix); process collection: 9; chunked evidence: 11; continuous depth collection: 22. Total focused passing tests: 165.
- Ordered-analysis parallel first run had an intermittent missing `delta.csv` in the existing late-execution test. Exact-test retry and full serial group passed. This is recorded, not treated as proof that the intermittent shutdown/test scheduling issue is fixed.
- `cargo check --release --workspace --all-targets`, `cargo fmt --all --check`, `git diff --check`: passed. Release profile used to reuse the existing test dependencies.
- Architecture suite: 166 passed, 2 existing failures: direct console count 383 exceeds the frozen migration baseline; `historical_dynamic_enhancement.rs` lacks unified observability initialization. Full workspace tests and live yield acceptance were not run. No merge/release claim.
- Independent read-only review found no blocking issue in this change. It explicitly distinguishes local caught-up evidence from proof of remote exchange silence.
- Cargo integration-target compilation unexpectedly rebuilt two launch binaries before the semantic fix. They were restored atomically from hash-verified original dependency executables, including original modification times. Final three launcher hashes and model hash match the prior verification. Subsequent research verification used `cargo build --release -p trading-research --lib` plus independent `rustc --test` harnesses to avoid launch-file promotion.
- Live PIDs 30578 and 31163 remain unchanged. No live restart, proxy change, old-sample rewrite, data/lock deletion or model change. The new source logic is not yet active in those processes.

Machine-readable record: `artifacts/verification/quiet_wall_recovery_20261011/verification.json`. Research harnesses were compiled under `/private/tmp/quiet-wall-verification.0Al8KO` against the newly built release core/infra/research libraries.
