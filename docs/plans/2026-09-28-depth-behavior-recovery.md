# Depth Behavior Attribution Recovery Implementation Plan

> **For Claude:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task.

**Goal:** Stop depth-behavior gap rejection from propagating indefinitely, use one clock domain for causality, and expose feature-specific health so missing cancellation/refill facts cannot be mistaken for zero.

**Architecture:** The ordered analysis worker remains the owner of attribution state. A pure boundary classifier separates primary invalidation from secondary overlap rejection, while a versioned publication carries both the optional behavior snapshot and its health to the driver and V1 API. Global order-book execution grade and Wall V2 semantics remain unchanged.

**Tech Stack:** Rust, Tokio watch channels, serde JSON contracts, Cargo tests.

---

### Task 1: Lock the gap-boundary semantics with failing tests

**Files:**
- Modify: `crates/trading-runtime/src/liquidity_depth_analysis_tests.rs`
- Modify: `crates/trading-runtime/src/liquidity_depth_analysis_delta.rs`

**Step 1: Write the failing tests**

Add tests that require:

- a primary invalidation at exchange time `200` to keep the boundary fixed at `200` when an overlapping interval ending at `250` is rejected;
- comparison against `execution_since_ms`, not local receive time;
- an interval starting at `200` or later to be eligible for attribution and recovery.

**Step 2: Run tests to verify they fail**

Run: `cargo test -p trading-runtime liquidity_depth_analysis -- --nocapture`

Expected: the new boundary tests fail because `reject_delta` advances the boundary and enqueue checks local receive time.

**Step 3: Implement the minimal boundary fix**

Split rejection recording from boundary invalidation. Only primary causal failures call invalidation. Make overlap checks use `execution_since_ms`; secondary overlap rejection must not mutate `invalid_through_ms`.

**Step 4: Run tests to verify they pass**

Run: `cargo test -p trading-runtime liquidity_depth_analysis -- --nocapture`

Expected: all liquidity depth-analysis tests pass.

### Task 2: Add the feature-specific health contract

**Files:**
- Modify: `crates/trading-core/src/liquidity_microstructure.rs`
- Modify: `crates/trading-core/src/liquidity_engine.rs`
- Modify: `crates/trading-runtime/src/liquidity_depth_analysis.rs`
- Modify: `crates/trading-runtime/src/liquidity_depth_analysis_delta.rs`
- Modify: `crates/trading-runtime/src/liquidity_engine_state.rs`
- Modify: `crates/trading-runtime/src/liquidity_engine_snapshot.rs`
- Modify: `crates/trading-runtime/src/liquidity_driver.rs`
- Test: `crates/trading-runtime/src/liquidity_depth_analysis_tests.rs`
- Test: `crates/trading-runtime/src/liquidity/service/http.rs`

**Step 1: Write failing contract tests**

Require a versioned health payload that distinguishes `WARMING_UP`, `HEALTHY`, and `DEGRADED`, preserves cumulative accepted/rejected counts, records the last reason and boundary, and appears in the V1 snapshot and health JSON.

**Step 2: Run tests to verify they fail**

Run: `cargo test -p trading-runtime depth_behavior -- --nocapture`

Expected: compilation/test failure because the health contract and publication fields do not exist.

**Step 3: Implement the minimal publication path**

Add `DepthBehaviorHealthV1` and `DepthBehaviorPublicationV1` in core. Replace the watch payload with the combined publication, update counters only in the ordered worker, copy the publication into driver state, and expose additive serde-defaulted fields in V1 snapshot and service health.

**Step 4: Run tests to verify they pass**

Run: `cargo test -p trading-runtime depth_behavior -- --nocapture`

Expected: health transition and HTTP contract tests pass.

### Task 3: Preserve fail-closed consumer semantics

**Files:**
- Modify only if a failing test proves it necessary: `crates/trading-runtime/src/app/microstructure_samples/rows.rs`
- Test: relevant sample tests under `crates/trading-runtime/src/app/tests/`

**Step 1: Write a failing sample test**

Require a degraded behavior publication to keep behavior feature fields absent rather than constructing a zero-valued behavior snapshot. The feature-specific health contract must carry the unavailable reason.

**Step 2: Run the focused test and verify failure**

Run: `cargo test -p trading-runtime microstructure -- --nocapture`

Expected: the new reason/readiness assertion fails.

**Step 3: Implement the minimal consumer guard**

Keep the existing optional behavior snapshot fail-closed. Use the new health field as the explicit reason contract. Do not change the CSV column protocol unless the failing test demonstrates that an existing consumer turns absence into zero.

**Step 4: Run the focused test and verify success**

Run: `cargo test -p trading-runtime microstructure -- --nocapture`

Expected: behavior-dependent sample tests pass.

### Task 4: Verify compatibility and quality

**Files:**
- Modify only if a failing compatibility test proves it necessary.

**Step 1: Format and run focused packages**

Run: `cargo fmt --all -- --check`

Run: `cargo test -p trading-core`

Run: `cargo test -p trading-runtime`

**Step 2: Run workspace checks**

Run: `cargo check --workspace --all-targets`

Run: `cargo test --workspace`

**Step 3: Inspect the final diff**

Confirm the change does not alter transport, Raw Tape, Wall calculations, model thresholds, OOS settlement, or global execution-grade gates.

**Step 4: Commit the implementation**

Commit the tested source, tests, design, and plan with a focused fix message. Do not include runtime artifacts or the main checkout's untracked `artifacts/data_quality/` directory.
