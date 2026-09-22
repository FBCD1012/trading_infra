# Absorption Episode Research Layer Implementation Plan

> **For Claude:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task.

**Goal:** Build an auditable research-only episode dataset that causally aligns aggressive flow with impacted-side depth behavior, Wall V2 lifecycle evidence, and subsequent price response.

**Architecture:** Add a pure episode contract and deterministic aggregation/classification helpers to `trading-research`, then add exact-local and coarse-history builders with explicit evidence tiers. Existing collectors and runtime protocols remain unchanged; generated datasets are immutable and Future OOS remains a separate later step.

**Tech Stack:** Rust, serde, existing `DepthCompactSecondV1`, existing aggTrade and Wall V2 archives, SHA-256 provenance, JSONL datasets.

---

### Task 1: Pure episode contract and impacted-side projection

**Files:**
- Create: `crates/trading-research/src/absorption_episode.rs`
- Modify: `crates/trading-research/src/lib.rs`

1. Write failing tests for buy-to-ask and sell-to-bid projection.
2. Write failing tests proving unsupported ratios remain `None` and values remain finite.
3. Implement protocol enums, source-quality fields, multi-scale facts and projection helpers.
4. Run `cargo test -p trading-research absorption_episode --lib`.

### Task 2: Deterministic exact-local aggregation

**Files:**
- Modify: `crates/trading-research/src/absorption_episode.rs`
- Create: `crates/trading-research/src/bin/build_absorption_episode_dataset.rs`

1. Write failing tests for causal cutoffs, multi-scale rollups and rejection of late/dropped rows.
2. Aggregate immutable aggTrade evidence and `DepthCompactSecondV1` by exchange-event cutoff.
3. Join the latest causal Wall V2 fact without forward-looking reads.
4. Persist immutable JSONL, manifest, source hashes and rejection counts.
5. Run focused unit and fixture tests.

### Task 3: Frozen interpretation contract

**Files:**
- Modify: `crates/trading-research/src/absorption_episode.rs`
- Create: `crates/trading-research/src/bin/fit_absorption_state_v1.rs`

1. Write failing tests for state precedence and `UNCONFIRMED` fallbacks.
2. Fit support and response thresholds on the training partition only.
3. Freeze the state artifact with dataset/code hashes and cutoff clocks.
4. Report state support and forward outcomes on validation/test without retuning.

### Task 4: Historical proxy adapter

**Files:**
- Create: `crates/trading-research/src/absorption_historical_proxy.rs`
- Create: `crates/trading-research/src/bin/build_absorption_historical_proxy.rs`

1. Write failing tests showing exact-only fields remain unavailable.
2. Map public aggregate trades and 30-second book depth to `HISTORICAL_PROXY` evidence.
3. Persist capacity/imbalance/capacity-change features and explicit limitations.
4. Compare proxy states with exact-local overlap without merging evidence tiers.

### Task 5: Verification

1. Run formatting and focused crate tests.
2. Run architecture boundary tests and `cargo check --workspace --all-targets`.
3. Build a fixture dataset twice and verify byte-identical output and hashes.
4. Audit missingness, rejection reasons, calendar coverage and class support.
5. Keep the result research-only; do not start or stop live processes and do not promote a model.
