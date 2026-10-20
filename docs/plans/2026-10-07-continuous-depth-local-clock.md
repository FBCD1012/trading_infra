# Continuous Depth Local Clock Implementation Plan

> **For Claude:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task.

**Goal:** Prevent a cross-machine clock ordering assumption from rejecting otherwise locally available continuous-depth observations.

**Architecture:** Keep legacy model/replay clock semantics unchanged. Add optional, versioned producer evidence with a separate local-availability quality epoch, and opt only the collection pipeline into receive/publish/poll/cutoff validation. Preserve raw clocks, retain bounded skew diagnostics, isolate the collection protocol and output directory.

**Tech Stack:** Rust core/runtime/research, immutable JSON seals, Bash launcher, Rust and Python regression tests.

---

## Scope and evidence

User approved this scope on 2026-10-07. The 19:00 window encountered depth ID 11755534107617: exchange E=1791370965773; local receipt=2026-10-07T11:02:45.772969Z (integer ms=1791370965772); publication=1791370965795; poll=1791370965950. Adjacent exchange update IDs were continuous. These clock numerals do not establish physical network latency or the physical cause of the offset.

No arbitrary millisecond allowance. Require local receive <= publication <= poll <= cutoff, both local and event ages <= 2000ms, positive clocks, E <= cutoff, unchanged source/certificate, continuity and monotone IDs/event/local clocks. Require new producer epoch evidence; never infer it for old sources. Real intermediate barriers remain visible even when polling misses them.

No model changes, live restart, data rewrite/deletion, Git merge/push. Current dirty feature checkout contains necessary uncommitted collector work unavailable in attached worktrees; modify only relevant files. Plan and changes remain uncommitted.

## Task 1: Red tests

- Modify `crates/trading-research/tests/continuous_depth_collection.rs`: replay the real +1ms intermediate frame, test +2/+17ms at a feature cut, retain raw diagnostics, restart/seal consistency, missing producer evidence and invalid local/future/stale clocks.
- Modify `crates/trading-runtime/src/liquidity_depth_analysis_tests.rs`: verify live producer keeps legacy epoch behavior while publishing the independent local epoch.
- Run `cargo test -p trading-research --test continuous_depth_collection local_clock -j2` and the focused runtime test; observe meaningful assertion failures before implementation.

## Task 2: Producer evidence

- Modify `crates/trading-core/src/adaptive_depth.rs`: optional `local_clock` evidence, independently versioned; bounded last skew and counter; raw timestamps unchanged.
- Modify `crates/trading-runtime/src/liquidity_wall_v2/engine.rs`: separate local epoch; regressions/stale/sequence/reset failures invalidate it, cross-clock ordering alone does not. Preserve legacy epoch and algorithms.
- Add core/runtime tests for resets, regressions and missing poll intervals. Run focused tests.

## Task 3: Collection-only policy

- Modify `crates/trading-research/src/adaptive_near_depth.rs`: explicit clock policy; legacy public inference/project APIs remain legacy; new local continuous projection checks causal availability and new epoch.
- Modify `crates/trading-research/src/continuous_depth_collection.rs`: `open_local_clock`, protocol `continuous_depth_collection.v2`, policy-specific sealed identity/rows/projection, bounded non-rejecting clock diagnostics. Dataset explicitly names the new feature clock protocol.
- Run collection, adaptive projection and continuous artifact regressions. Old records stay readable under legacy constructor; incompatible identities cannot mix.

## Task 4: Launcher and verification

- Modify `crates/trading-research/src/bin/fixed_joint_probability_oos.rs`: collection-only opt-in and CLI mode identity.
- Modify `scripts/start_continuous_depth_collection_live.sh`: default new output directory `continuous_depth_collection_v3`; retain v1/v2.
- Update launcher regression fixture/expectations and test startup compatibility checks.
- Run affected Rust tests, script/terminal tests, `cargo fmt --all -- --check`, `cargo check --workspace --all-targets -j2`, architecture tests; report pre-existing failures separately. Build release source+collector, verify model SHA unchanged. No simultaneous stress/live latency benchmark.
- Request read-only code review per review skill, address findings with tests. Record exact test outcomes and limitations below.

## Results

Implemented in place; no live restart, merge/push, model edits or sample rewrites.

- Red/green: the real timestamp fixture and +1/+2/+17ms phase cases previously rejected a locally available window; new collection accepts them while legacy collection still rejects the old ordering.
- Optional producer `local_clock` evidence has its own quality epoch, bounded ahead count and last raw clock pair. Unknown/missing evidence fails closed. Existing legacy epoch and inference/project APIs retain legacy semantics.
- Local receipt regressions, >2000ms receipt hiatus, queued local/event staleness, invalid times, sequence invalidation and reconnects advance the new epoch. Future event timestamps and local publication/poll/cutoff violations remain rejected.
- Read-only code review identified initially missing queued-staleness/receipt-hiatus barriers; added a failing test and fixed them. The local-age test now isolates this condition from event age and recovery gaps.
- Non-rejecting clock observations are retained in sealed depth rows/report/Trace; historical skew is not counted as a new-window observation. No additional terminal lines.
- Collection schema v2 / feature protocol v2 are isolated in default `logs/continuous_depth_collection_v3`. Existing v1/v2 directories remain unchanged; old source binaries cannot silently satisfy the new readiness check.

Verification so far:

- Collector integration: 22 passed; adaptive projection: 9 passed; legacy/raw Wall replay: 31 passed; continuous artifact test: 1 ignored (requires immutable local reconstruction artifact).
- Runtime library: 833 passed, 7 ignored; runtime Wall replay: 5 passed. Initial sandbox run denied 5 tests their disposable loopback listener; the permitted rerun passed all tests.
- Research library: 342 passed, 4 ignored.
- Launcher/PTY regressions: 33 passed; script syntax and changed-file rustfmt checks passed; `git diff --check` passed.
- Workspace fmt check reports one pre-existing module-order difference in `crates/trading-research/src/lib.rs`, outside this repair; left untouched.
- Frozen bundle SHA-256 unchanged: `5ca31bea55b13ab6dd366abde02e911f7ba0e97bdcf42b16999affe6807812c9`.

- `cargo check --workspace --all-targets -j2 --quiet`: passed.
- Architecture: 166 passed, 2 pre-existing failures unchanged: `historical_dynamic_enhancement.rs` lacks unified observability initialization; direct console count 382 exceeds the migration baseline. No full-workspace test success claim; unrelated architecture/formatting issues left intact.

- Core adaptive facts: 2 passed; continuous exact-price evidence: 5 passed.
- Release build passed: `cargo build --release -p trading_system --bin trading_system -p trading-research --bin fixed_joint_probability_oos -j2 --quiet`.
- Post-build local HTTP/PTY regression: 1 passed (3.074s total), new binary exits successfully after one Ctrl-C and retains the compact panel contract; no exchange/live source used.
- New source binary SHA-256: `655e3cafb05e2c849864da17224cf2a2dc46ddd39fcdf60d6621f2fb9f74bcce`.
- New collector binary SHA-256: `85c87fccc445fbeb445d5c20c642176e710ed6fdc33117eb89788231a870269b`.

No claim of a new live sample-rate improvement or of a proven physical cause for the clock offset. Original live source PID 91616 and collector PID 92712 were verified still running on the prior build. This turn did not restart them. Stop the existing owned collection session before relaunching `scripts/start_continuous_depth_collection_live.sh`; both source and collector need the new binary. The launcher explicitly refuses silently reusing an old shared source without local-clock evidence.
