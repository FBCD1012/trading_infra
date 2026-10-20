# Continuous Depth Evidence Pipeline Implementation Plan

> **For Claude:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task.

**Goal:** Continuously persist receipt-causal exact-price depth phases and matched trade/Path/settlement evidence without an expiry or a sample-count stop.

**Architecture:** Reuse the Liquidity API's `adaptive_depth.continuous`, existing WallPoller, continuous projector, frozen original joint collector and its settlement policy. Add an opt-in collection mode to the existing operator-owned lifecycle, with a separate output directory. No enhancement model fitting/promotion, no trading, no change to Raw Tape retention. Immutable per-window evidence uses the existing atomic storage implementation; original ledgers retain trade/Path records and settlements.

**Tech Stack:** Rust Research + existing Infra storage/locks/disk guard, Binance Liquidity APIs, macOS Bash 3.2 launcher, Python lifecycle fixtures.

## Approved boundaries

- User approved A then replaced the three-month retention requirement with continuous disk persistence. No automatic expiry/deletion, no 1,000-sample stop. Disk reserve remains explicit; failure stops the collector and preserves data.
- T0/120/180 phase cuts and T0+600 settlement keep the current original-joint label. This is not entry+600 and not arbitrary-time full-book history. Every selected phase keeps exact certified prices/quantities and clocks; rejected phases stay inspectable.
- Retain intermediate quality/source/sequence barrier evidence. Missing/stale/overflow/restart never becomes a zero feature or a retrospectively repaired prospective phase.
- Use a new directory and collection-only CLI; base calculations are context, not trading signals. Existing OOS/model outputs remain untouched.
- Current dirty branch contains required uncommitted continuous APIs; attached old worktrees lack these dependencies. Work in the current checkout, preserve all unrelated changes. No commit/push/cleanup/live restart is authorized.

## Task 1 — Durable bounded phase collector (TDD)

Create `crates/trading-research/tests/continuous_depth_collection.rs`, then `src/continuous_depth_collection.rs` and the library export. Tests start red for the missing module.

API: `ContinuousCollection::open(path, started_ms, minimum_free_bytes)`, `ingest(batch, failed, overflow, now)`, `stats()`, `report(now)`; immutable windows store phase receipts, all observed intermediate barrier reasons and projected features. Only the latest complete book plus three selected books stay in memory. The projection reuses `project_received_continuous`; expose a small same-protocol transition validator rather than duplicate quality rules.

Tests: exact sub-20bps radius and saved price rows; no future phase backfill; intermediate gap despite healthy endpoints; source/epoch change; poll failures/overflow; bounded catch-up; restart leaves old records intact and rejects interrupted windows; checksum and duplicate/conflict handling; low disk causes no data deletion. Commands: `cargo test -p trading-research --test continuous_depth_collection -j2` (red, then green).

## Task 2 — Matched context and operator integration (TDD)

Add `--collect-continuous-depth` and disk reserve option to `src/bin/fixed_joint_probability_oos.rs`; no separate depth HTTP client or redundant Binance connection. In this mode run only the frozen original inference as context; poll depth independently of a successful trade fetch. Save depth windows even if the original context is rejected. Keep matched predictions and settlements in existing durable ledgers, count depth-ready separately from truly paired settled samples. Reuse original recovery/deadline code. CLI renders collection counters and freshness in-place, no direction-to-open instruction.

Test collector context-source matching, valid/flat/unavailable settlement accounting, and startup options; existing ignored synthetic end-to-end fixture can validate the joined artifacts. Validate that normal OOS behavior stays unchanged without the new option.

## Task 3 — Single-command launcher and verification (TDD)

Create `scripts/start_continuous_depth_collection_live.sh` wrapping the existing fixed-joint launcher with a dedicated directory and the collection option. Extend `scripts/start_fixed_joint_probability_live.sh` only for opt-in argument forwarding and mandatory continuous API capability/readiness when collecting. Reuse shared REST cooldown, process ownership, supervision and signal cleanup. Never kill an externally owned producer.

Write launcher red tests before edits, then run the focused tests plus existing lifecycle tests under the real host permissions needed for `ps`. Run `bash -n`, affected Rust tests, scoped rustfmt, workspace check and proportionate regressions, and build the three required release binaries serially with `-j2`. Independent code review before claiming completion. Do not start market collection without explicit launch authorization; provide the verified command and storage/schema limitations.

## Storage and acceptance

Per-window phase records are immutable and checksum-sealed, not dependent on the seven-day Tape surviving. A collector restart must not manufacture receipt evidence for downtime. Reports distinguish depth captured, depth eligible, base context matched, pending, paired valid, flat and unavailable. Model/protocol identity remains in the original ledger. Sampling at phase cuts cannot recover same-wall tick-by-tick lifecycles after Raw Tape expires; this pipeline is for the approved continuous-radius feature protocol.

## Operator contract implemented

Entry point: `scripts/start_continuous_depth_collection_live.sh`. Default output: `logs/continuous_depth_collection_v1`; training evidence is under `continuous_depth/windows/<T0_ms>/`:

- `phase_0.json`, `phase_120000.json`, `phase_180000.json`: exact certified prices/quantities, coverage certificate, local receipt clock, exchange clock, sequence, quality epoch and producer/engine identity. A missing phase has an explicit null observation.
- `depth.json`: continuous common-radius 19-field projection or rejection, bounded observed intermediate barrier reasons and truncation flag. No fixed bps grid.
- `context.json`: frozen original prediction plus the canonical 99-field M2/M3/Path/trade context, producer match and joint eligibility. No enhanced model runs.
- `settlement.json`: existing T0+600s settlement evidence; an eligible record includes the `DatasetRow` shape (`context`, `depth`, `base`, three-state `outcome`). Null `dataset` is not a training sample.
- `continuous_depth/report.json`: current depth health and cumulative depth, pairing, pending, flat and unavailable counts. This is the collection status authority; collection mode does not recompute a full OOS evaluation every tick.

Every immutable window record is SHA-256 sealed and written through Infra atomic storage with file+parent sync. Startup validates saved phase checksums and reproduces continuous features before resuming. Incomplete prior windows are retained and explicitly rejected; existing files are not overwritten. No expiry or sample target. Disk reserve is 15 GiB by default (`--collection-minimum-free-bytes`); low disk fails closed without deleting evidence. Raw Tape's existing retention is unchanged.

The reused poller's timestamp/publication and drain watermark now share a short mutex boundary (never held across HTTP). Only cuts strictly below the atomic watermark are frozen, including correct handling of same-millisecond publication at M3. Original settlement payloads are released from memory only after durable pairing; full books and pending payloads stay bounded. Dedup identity sets and startup ledger scanning still grow with retained history; this is not a claim of constant total process memory.

The five-row collection panel redraws in place on a terminal; pipes receive bounded status updates. Depth failure is independently shown in CLI, Trace health and report, and leaves rejected evidence while waiting for recovery. Persistent trade-source failure retains the existing owned-process shutdown policy. Startup requires exact-depth protocol, source identity, current clocks and valid coverage/levels. Shared sources/gateway are never implicitly killed. No live launch, promotion, cleanup, commit or push is part of this implementation.

## Verification recorded on 2026-10-06

- `cargo check --workspace --all-targets -j2 --quiet`: passed.
- Research library: 341 passed, 4 artifact-dependent tests ignored. CLI: 3 passed. Continuous collector: 9 passed. Adaptive/continuous feature regression: 9 passed. Available context: 6 passed, 1 artifact-dependent test ignored.
- `python3 -m unittest scripts.tests.test_fixed_joint_probability_live`: 32 passed (real host process visibility, temporary simulation processes only); covers startup, continuous input readiness, missing identity, cooldown, failure cleanup, safe takeover and Ctrl-C. Scoped `rustfmt --check`, `bash -n` and `git diff --check`: passed.
- Independent static review: final-cut race fixed with atomic watermark; per-tick historical quadratic work removed in collection mode; depth health and provenance readiness fixed; no remaining P1/P2 findings in re-review.
- Whole-repository architecture checks: 166 passed, 2 failed. `historical_dynamic_enhancement.rs` lacks unified observability initialization, and total `println!/eprintln!` calls are 382 versus baseline 376. These existing out-of-scope files/baselines were not altered to force a green result. Full `cargo test --workspace` was not run.
- No natural-market capture or sustained disk-fault test was performed in this turn. Unit fixtures validate failure semantics, not future absence of exchange/network/disk interruptions.
- Release build passed for `trading_system`, `binance_rest_gateway` and `fixed_joint_probability_oos`. The release collector passed `--collect-continuous-depth --validate-only` with the default frozen artifact. No collection process was started.

Release SHA-256:

```text
fixed_joint_probability_oos a6624861d7b1c8e197a4bf87d16811b641bf8b9fdb2f8a03b77f5bef7dc80796
trading_system              0c680c25239293c42d9bc8b5212c910ab599f73358ed12873f1debd6722ca6ac
binance_rest_gateway        aa75884c094928373b2a5482cdff2ba51b72bff464d8ad8537350f01552c3cf0
```

Start manually from the project root:

```bash
cd /Users/dongqing/trading_system &&
TRADING_RUNTIME_ROOT="$PWD" bash scripts/start_continuous_depth_collection_live.sh
```
