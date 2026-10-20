# Continuous Depth Conservative Repair Implementation Plan

> **For Claude:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task.

**Goal:** Recover exhausted snapshot coverage and make rejected-window causes inspectable, without changing model admission or old evidence.

**Architecture:** Reuse the existing single-flight depth snapshot/Tape/delta bridge and REST shared gateway. Only coverage exhaustion requests a bounded additional resync; sequence and clock gates stay unchanged. Add bounded diagnostic payloads to rejection evidence, retaining legacy reason codes and immutable readers.

**Tech Stack:** Rust core/infra/runtime/research, existing JSON/CSV seals and Trace, macOS.

## Approved design and boundaries

User explicitly selected the conservative repair: automatic coverage refresh, clock and late-trade diagnostics only. Arbitrary clock-skew tolerance and silent sample salvage were rejected. No model changes, old sample rewrites, live restart, merge, push or deletion. New diagnostics do not certify affected windows as usable.

Current branch is `codex/wall-evidence-continuity`. Required continuous collector and depth APIs are uncommitted here and absent from attached older worktrees; preserve this checkout and all unrelated edits instead of creating a clean checkout that drops those dependencies. No commit is authorized. Run one low-parallelism test/build job at a time; this is not a live latency benchmark.

## Task 1: Restore coverage through existing recovery

Files: `crates/trading-runtime/src/liquidity_depth_resync.rs`, `liquidity_driver.rs`.

1. Add tests with a real OrderBook snapshot and sequenced deltas moving its best prices outside the certificate. Cover positive/sub-grid radius, missing certificate, no bridge, absent book, both directions, request already owned, and bounded repeat attempts.
2. Run `cargo test -p trading-runtime --lib coverage_refresh -j2`; confirm missing recovery behavior is exposed before implementation.
3. Add a pure O(1) coverage predicate using best bid/ask and the original certificate. Request only when Wall is enabled, a bridged Ready book has exhausted its common radius, no recovery is pending and at least 60 seconds elapsed since the last REST resync attempt. This interval bounds successful refresh storms; it does not bypass existing failure backoff, shared budget or 418 cooldown. Do not widen a certificate using observed delta extent.
4. Route through the existing reset + durable snapshot + delta reconciliation path. Record the old certificate, mid and reason once per refresh attempt in Trace.
5. Re-run coverage tests and existing resync/handoff tests. Verify only a new snapshot restores certification and no concurrent request is possible.

## Task 2: Preserve detailed clock/barrier evidence

Files: `crates/trading-research/src/adaptive_near_depth.rs`, `continuous_depth_collection.rs`, `tests/continuous_depth_collection.rs`.

1. Add failing persisted-record tests for a 2ms exchange-ahead clock, stale local receipt, epoch change, truncation and legacy restart. Assert original rejection and zero eligibility stay unchanged.
2. Record offending depth/event/local publication/poll clocks, ages, cutoff, depth update ID, source identity, epoch and prior evidence in the existing bounded barrier entry; do not copy the full book for each error.
3. Include explicit diagnostic flags alongside unchanged admission reason codes; maintain aggregate per-reason counts even after the first 64 detailed barriers are full. Expose latest diagnostic in report, with concise existing five-line CLI wording; no per-frame terminal output.
4. Run collector and adaptive-depth tests, including old immutable seals/recovery and no-future-backfill tests.

## Task 3: Trace late trades without altering frozen predictions

Files: `crates/trading-research/src/fixed_joint_oos.rs` and its unit tests.

1. Extend the existing late-new-trade test to require evidence in the rejected window ledger: frozen second, previous maximum trade ID, offending aggregate ID, trade time, original local receipt, API publication and consumer receipt. Record whether the trade was received before the prior freeze, without labelling a specific transport/queue cause from incomplete evidence.
2. Refactor rejection persistence to allow optional evidence while keeping ordinary rejection keys/reasons and old-reader compatibility unchanged. Emit the same evidence via existing Trace on rejection only.
3. Verify late trades still reject the window and cannot rewrite frozen features; healthy paths remain unchanged.

## Verification and delivery

- Focused red/green evidence for every changed behavior; sequential affected runtime/research suites and `cargo check --workspace --all-targets -j2`.
- Scoped formatting and `git diff --check`; distinguish existing unrelated failures.
- Independent read-only review under requesting-code-review, then address material findings and rerun tests.
- Build affected release binaries, no live launch. Check source-hash identity impact before providing a restart command; do not reset output directories or locks.
- Record results here. Natural-market improvement remains unverified until the user restarts the repaired producer/collector and new complete windows settle.

## Implementation record

- Coverage exhaustion now requests the existing resync path only for a bridged, certified book with zero common radius and enabled Wall consumer. Extra successful refreshes have a 60-second lower interval; existing single-flight, failure backoff, shared REST budget/cooldown and Tape recovery remain in charge. Positive radii below 0.1 bps still do not trigger a refresh.
- Clock checks are unchanged. New bounded diagnostics retain both frames' raw event/receive/publication/poll clocks, IDs, certificate, epoch and explicit violation flags. Legacy top-level reason codes remain stable. All barriers count into per-reason/per-flag aggregates even beyond 64 retained detail entries; the latest evidence is preserved separately and exposed via report/Trace. A flag is counted once per barrier, even if present in both frames.
- Late-trade rejections retain raw trade IDs/clocks, source publication/consumer receipt, the prior frozen point's input receipt and the current ingestion watermark. The original reject predicate is unchanged. The evidence distinguishes a previously received trade from a newly received trade without asserting an unproven network/queue cause.
- Default new collection output is `logs/continuous_depth_collection_v2` because changing the collector source changes its build identity. `v1` and all frozen models are untouched; no identity bypass or migration of rejected samples.
- Independent read-only review found no P1/P2 issue in scope. Operational caveat: the v2 launcher does not acquire the v1 output lock and may reuse an old Liquidity producer. The old session must be gracefully stopped and the new producer loaded before evaluating the repair; no live restart performed here.

## Verification so far

- Red: 2 new collector assertions failed on missing detailed clocks/count evidence; an additional truncation aggregate assertion failed (expected 101, got null). All 14 collector tests subsequently passed.
- Red: existing late-trade rejection test failed on missing `late_trade_freeze_diagnostic.v1`; after implementation, both early-received and late-received cases pass as part of the research suite.
- Red: coverage test first exposed the absent API, then a compiled old-behavior baseline (`None`) failed on missing refresh. Real-book fixture cent rounding and floating-point comparison were corrected without changing production predicates. Runtime suite passes with both directions, sub-grid radius, single-flight and real snapshot/delta rebridge regressions.
- Runtime library: **833 passed, 7 ignored, 0 failed**.
- Research library: **342 passed, 4 ignored, 0 failed**.
- Collector: **14 passed**; adaptive depth: **9 passed**; canonical available context: **6 passed, 1 ignored**; collector CLI binary: **3 passed**.
- Launcher default-directory assertion failed first, then passed after switching to v2. Scoped Rust formatting, `bash -n` and `git diff --check` passed.
- Frozen model SHA-256 remains `5ca31bea55b13ab6dd366abde02e911f7ba0e97bdcf42b16999affe6807812c9`.

This is a conservative recovery/diagnostic repair, **not proof that clock skew or late-trade incidence is solved**. Those records still fail the original gates. No claim of improved natural-market yield is made before prospective verification.

### Additional verification

- `cargo check --workspace --all-targets -j2 --quiet`: passed.
- Local fake-source launcher/terminal suite: 33 passed in 140.2s. Process-list permission was scoped to test fixtures; no exchange request or live-process shutdown. The terminal test in this first pass used the existing release binary and will be repeated after the new release build.
- Architecture suite: 166 passed, 2 failed. These match the previously documented baseline: `historical_dynamic_enhancement.rs` lacks unified observability initialization; direct console writes are 382 versus the old 376 cap. This repair adds no console writes, and neither unrelated baseline is changed. Full workspace tests are not claimed to pass; no merge/push performed.

### Release verification complete

- `cargo build --release -p trading_system --bin trading_system -p trading-research --bin fixed_joint_probability_oos -j2`: passed (3m16s).
- New release binary: local HTTP 503 fixture + real PTY five-row redraw/one Ctrl-C shutdown test passed (2.822s), with no exchange access or real capture process changes.
- New release binary: `--collect-continuous-depth --validate-only` passed using the existing frozen bundle and a separate temporary runtime root. No production ledger was opened.
- Final scoped format checks and `git diff --check`: passed. Full `cargo test --workspace` not run.

| File | SHA-256 |
| --- | --- |
| `target/release/trading_system` | `7ff1f6c147fdc86e16502c7b605a4392325158be3e7f338ee113238de6b0d9d4` |
| `target/release/fixed_joint_probability_oos` | `f5d406d609bc656ae4b5fd55a7c34ad6b6bdfe8324478967ddfecb6e32914c45` |
| frozen `model.json` (unchanged) | `5ca31bea55b13ab6dd366abde02e911f7ba0e97bdcf42b16999affe6807812c9` |

All current model/sample files and running producers/collectors are preserved. Changes remain uncommitted on the existing branch. After operator-authorized graceful shutdown of the old session and loading the new producer, start the normal `scripts/start_continuous_depth_collection_live.sh` entrypoint. It defaults to v2; v1 remains historical evidence. Reusing a separately owned old producer does not activate the runtime repair. Observe future complete windows and inspect `depth.coverage.refresh_requested`, barrier flag counts and late-trade rejection evidence before claiming natural-market improvement.
