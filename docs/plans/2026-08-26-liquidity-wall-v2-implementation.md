# Liquidity Wall V2 Implementation Plan

> **For Codex:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task.

**Goal:** Replace the runtime liquidity-wall engine with a deterministic V2 engine based on continuous BPS topology, explicit execution/cancellation evidence, auditable lifecycle states, permanent wall-fact storage, and V2-only supported runtime APIs.

**Architecture:** Put protocol and model-neutral wall facts in `trading-core`, Binance wire evidence and storage primitives in `trading-infra`, and topology/lifecycle/runtime orchestration in `trading-runtime`. Preserve V1 readers only for historical audit. Migrate every supported runtime consumer in one release and fail closed on stale or discontinuous data.

**Tech Stack:** Rust workspace, Tokio, Axum, Serde, CSV/Gzip, SHA-256 manifests, existing Binance WebSocket infrastructure, deterministic unit/replay tests.

---

## Non-negotiable compatibility and safety rules

- Do not train, calibrate, or replace any model artifact.
- Do not enable live trading.
- Preserve all historical CSV/JSON/SQLite readers and existing research assets.
- Do not map removed V1 wall scores to `0`, `1`, or another synthetic value.
- On source gaps, stale inputs, reconnects, or unresolved attribution, emit `Unresolved`/`Unavailable`; never fall back to V1 inference.
- Preserve raw 100ms depth rotation. Permanently retain only V2 topology and lifecycle facts.
- Stop only V2 research persistence below the configured free-space floor; keep market data, strategy, and settlement services alive.
- Every milestone is committed independently and remains reversible.

## Task 1: Freeze V1 behavior and add V2 contracts/configuration

**Files:**

- Modify: `crates/trading-core/src/liquidity_service.rs`
- Modify: `crates/trading-core/src/liquidity_domain.rs`
- Modify: `crates/trading-core/src/lib.rs`
- Modify: `crates/trading-runtime/src/config.rs`
- Modify: `config.yaml`
- Test: adjacent `#[cfg(test)]` modules and existing configuration tests

**Steps:**

1. Add failing serialization round-trip tests for all requested V2 enums and records.
2. Add failing configuration tests for cumulative shares, quantiles, freshness, lifecycle thresholds, archive settings, and the 15 GiB disk floor.
3. Implement `WallLifecycleStateV2`, `WallInterpretationV2`, `WallEvidenceReasonV2`, `WallObservationV2`, `WallLifecycleEventV2`, `EmpiricalLiquiditySegmentV1`, `LiquidityApiSnapshotV2`, and `LiquidityApiEventV2`.
4. Implement validated `wall_v2` configuration with defaults equal to the approved plan.
5. Keep V1 types readable but mark them as historical/runtime-unsupported in module documentation.
6. Run focused tests and commit.

## Task 2: Preserve complete Binance event evidence

**Files:**

- Modify: `crates/trading-infra/src/binance_ws.rs`
- Modify: relevant REST/replay parsers in `crates/trading-infra/src/`
- Modify: runtime ingestion adapters that construct normalized aggregate trades
- Test: Binance parsing tests and fixture/replay tests

**Steps:**

1. Add failing tests proving `a/f/l/p/q/T/m` survive parsing and normalization.
2. Add failing tests for `E/T/U/u/pu` continuity metadata and separate event/transaction/receive clocks.
3. Extend aggregate-trade evidence without changing old deserialization behavior.
4. Ensure event identity and ordering are deterministic across live and replay inputs.
5. Run focused tests and commit.

## Task 3: Implement empirical order-book topology

**Files:**

- Create: `crates/trading-runtime/src/liquidity_wall_v2/topology.rs`
- Create: `crates/trading-runtime/src/liquidity_wall_v2/mod.rs`
- Modify: `crates/trading-runtime/src/lib.rs`
- Test: topology unit tests and deterministic snapshot fixtures

**Steps:**

1. Write failing tests for continuous BPS distance and shallow/deep books producing different boundaries.
2. Write failing tests for cumulative-notional boundaries at 5/15/30/50/70/85/95/100 percent.
3. Write failing tests for a gap boundary requiring both `gap > 3 × median` and `gap > Q95`.
4. Implement side-independent sorting, actual coverage, merged boundary reasons, and segment facts without interpolation.
5. Verify no fixed 3/5/10 BPS or fixed USDT-width boundary appears in V2.
6. Run focused tests and commit.

## Task 4: Implement relative wall candidates and clustering

**Files:**

- Create: `crates/trading-runtime/src/liquidity_wall_v2/candidates.rs`
- Modify: `crates/trading-runtime/src/liquidity_wall_v2/mod.rs`
- Test: candidate and clustering unit tests

**Steps:**

1. Add failing tests for the minimum 20 peers, local 50-level median, 4× ratio, 1% side share, and 100,000 USDT floor.
2. Add scale-invariance tests where all visible quantities are multiplied equally.
3. Add tests proving equal absolute notional is treated differently in different book-depth regimes.
4. Add tests for Q75 adjacency clustering and separate distant walls.
5. Implement deterministic candidate facts, ranks, percentiles, front/back depth, opposite cumulative-position ratio, and coverage clipping.
6. Run focused tests and commit.

## Task 5: Implement attribution and lifecycle state machine

**Files:**

- Create: `crates/trading-runtime/src/liquidity_wall_v2/attribution.rs`
- Create: `crates/trading-runtime/src/liquidity_wall_v2/lifecycle.rs`
- Modify: `crates/trading-runtime/src/liquidity_wall_v2/mod.rs`
- Test: attribution/lifecycle unit tests and ordered-event fixtures

**Steps:**

1. Add failing tests for 250 ms late trades correcting provisional removals.
2. Add failing tests for execution, refill, absorption, multiple execution-refill cycles, and possible iceberg.
3. Add failing tests proving pure executions and far-away ordinary cancellation are never spoofing.
4. Add the full strict spoof conjunction: relative wall, ≤10 s life, ≥80% withdrawal, ≥50% distance approach without crossing, ≤10% matched trades, continuous sequence, all three sources ≤1 s, and completed attribution.
5. Add fail-closed tests for gaps, stale inputs, reconnects, and unmatched removals.
6. Implement incremental identity without fixed band or bucket price.
7. Run focused tests and commit.

## Task 6: Add V2 tapes and permanent partition storage

**Files:**

- Create: `crates/trading-infra/src/liquidity_wall_storage.rs`
- Modify: `crates/trading-infra/src/lib.rs`
- Modify: runtime recorder integration
- Test: storage round-trip, crash recovery, manifest, and disk-guard tests

**Steps:**

1. Add schema tests for `depth_context.v1` and `agg_trade_evidence.v1` rotation.
2. Add hourly immutable `.csv.gz` partition tests for `wall_topology.v1` and `wall_lifecycle.v2`.
3. Add manifest tests for row count, min/max timestamp, schema, run ID, config hash, and checksum.
4. Implement staging-file recovery and atomic publication.
5. Implement a 15 GiB configurable free-space guard that pauses only V2 persistence and never deletes history.
6. Run focused tests and commit.

## Task 7: Wire the V2 runtime and warmup behavior

**Files:**

- Modify: Liquidity Service orchestration in `crates/trading-runtime/src/`
- Modify: `crates/trading-runtime/src/liquidity_monitor.rs`
- Modify: health/state structures
- Test: runtime replay, warmup, reconnect, and health tests

**Steps:**

1. Add failing tests for the 30-second cold-start warmup and no inherited V1 identity.
2. Feed depth, bookTicker, and complete aggregate-trade evidence into one ordered V2 engine.
3. Emit topology once per second and lifecycle events immediately on changes.
4. Expose source ages, continuity, coverage, pending attribution, persistence status, free disk, and persistence pause state.
5. Verify a reconnect yields `Unavailable` and a fresh warmup instead of withdrawal/reappearance events.
6. Run focused tests and commit.

## Task 8: Publish V2 API and migrate supported clients

**Files:**

- Modify: `crates/trading-runtime/src/liquidity_http.rs`
- Modify: runtime API clients and wrappers
- Modify: CLI/display modules
- Test: HTTP contract, client, and display tests

**Steps:**

1. Add failing HTTP tests for `/v2/liquidity/snapshot` and `/v2/liquidity/events`.
2. Add V2 health fields and freshness/continuity semantics.
3. Migrate every supported runtime client to V2 in the same commit.
4. Remove V1 routes as supported runtime endpoints while preserving V1 file/state readers.
5. Ensure terminal output names evidence/state directly and never prints composite wall scores.
6. Run focused tests and commit.

## Task 9: Migrate Alpha, market structure, Crowd Entry, and ten-minute context

**Files:**

- Modify: Alpha and pre-strategy wall consumers
- Modify: Crowd Entry wall recording integration
- Modify: `crates/trading-runtime/src/alpha/ten_minute_pricing.rs`
- Modify: ten-minute context diagnostics and tests

**Steps:**

1. Add failing semantic tests: only confirmed/absorbing/iceberg confirm a wall; strict spoof may veto; unresolved states remain neutral.
2. Make Crowd Entry record V2 facts without feeding them into existing Monte Carlo probability.
3. Set old `absorption_score` and `refill_score` inputs to missing and add them to `withheld_features`.
4. Remove the flow-state fallback that fabricates old wall scores.
5. Prove all other order-book features remain populated and M2/M3 do not stop because the two features are withheld.
6. Run focused tests and commit.

## Task 10: Retire the V1 runtime wall engine

**Files:**

- Remove/trim: `crates/trading-runtime/src/liquidity_levels.rs`
- Remove/trim: `crates/trading-runtime/src/liquidity_wall_state.rs`
- Modify: old wall score code in `liquidity_monitor.rs`
- Preserve: V1 historical compatibility readers and fixtures

**Steps:**

1. Verify no supported runtime command, API, script, or consumer references fixed-price buckets, 3/5/10 BPS wall bands, or composite wall scores.
2. Archive (do not migrate) the old `liquidity_wall_state.json` through the existing recoverable archive mechanism.
3. Delete the old runtime detector, score accumulation, fixed-band identity, and fallback branches.
4. Retain and test V1 historical loading only.
5. Run architecture checks and commit.

## Task 11: Performance and deterministic replay validation

**Files:**

- Add: deterministic 1000-level replay fixtures/bench harness
- Modify: performance-sensitive V2 modules only if measurements require it

**Steps:**

1. Verify fixed replay output is byte-for-byte deterministic.
2. Measure 1000 levels per side and require P95 ≤10 ms, P99 ≤25 ms for one incremental update.
3. Confirm no duplicate lifecycle events, no silent sequence break, and no false withdrawal on reconnect.
4. Record benchmark environment and results in `docs/reports/`.
5. Commit benchmark evidence.

## Task 12: Full regression and dry-run release gate

**Files:**

- Modify only defects revealed by validation
- Add: final release report in `docs/reports/`

**Steps:**

1. Run `cargo fmt --check`.
2. Run `cargo check --workspace --all-targets`.
3. Run `cargo test --workspace --all-targets`.
4. Run architecture, start-script, process-cleanup, historical-schema, and frozen-model regression suites.
5. Build release binaries and verify configuration in read-only mode.
6. Start research/dry-run only for at least two hours and at least 12 full ten-minute windows.
7. Require no silent sequence gaps, false wall withdrawals, duplicate lifecycle events, schema/archive failures, settlement regressions, or unintended probability changes.
8. Produce a release/rollback report. Do not enable formal trading without a separate explicit authorization.

## Rollback policy

- Stop the new dry-run processes before rolling back code.
- Revert only the failed milestone commit.
- Never delete V2 fact partitions or old research/model assets during code rollback.
- If a new protocol consumer fails, revert the entire API-and-consumer migration milestone together; do not re-enable V1 inference as a hidden fallback.
