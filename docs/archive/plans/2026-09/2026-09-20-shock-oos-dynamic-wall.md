# Shock Candidate OOS Dynamic Wall Implementation Plan

> **For Claude:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task.

**Goal:** Add causal dynamic wall features to the existing shock candidate Future OOS workflow without changing its frozen trigger or settlement behavior.

**Architecture:** Keep Wall V2 as the factual lifecycle source and derive a compact research-only feature frame inside `trading-research`. Upgrade the OOS ledger identity to V3 and use a new output directory so existing V2 evidence remains immutable.

**Tech Stack:** Rust, serde JSONL, existing Wall V2 snapshots, existing aggTrade facts, shell launcher tests.

---

### Task 1: Define dynamic wall feature contracts

**Files:**
- Modify: `crates/trading-research/src/shock_candidate_oos.rs`

1. Add failing tests for causal snapshot selection, retreat elasticity, wall migration, regularized price-response efficiency, and refill resilience.
2. Run the focused library tests and verify failures are caused by missing contracts/functions.
3. Add serializable compact feature structs with optional values and explicit quality reasons.
4. Run focused tests to green.

### Task 2: Build features from Wall history and trades

**Files:**
- Modify: `crates/trading-research/src/shock_candidate_oos.rs`

1. Add failing fixtures containing two Wall snapshots and causal aggTrades.
2. Verify future snapshots are excluded and near-zero flow never creates non-finite output.
3. Implement the minimal bounded-history feature builder.
4. Verify all new and existing module tests.

### Task 3: Persist V3 observations without changing trigger behavior

**Files:**
- Modify: `crates/trading-research/src/shock_candidate_oos.rs`
- Modify: `crates/trading-research/src/bin/shock_candidate_oos.rs`

1. Add a failing compatibility test proving identical trade input yields the same frozen state and trigger with or without dynamic Wall evidence.
2. Upgrade protocol identity and attach the optional dynamic feature frame to observations.
3. Preserve explicit absence reasons when Wall evidence is insufficient.
4. Run focused library and binary tests.

### Task 4: Update launcher and operator report

**Files:**
- Modify: `scripts/start_shock_candidate_oos_live.sh`
- Modify: `docs/operations/shock-candidate-future-oos.md`
- Test: add or update the focused launcher test under `scripts/tests/`

1. Write a failing launcher assertion for the V3 output directory and identity.
2. Point only new runs to `logs/shock_candidate_future_oos_v3`.
3. Document that dynamic Wall features are research-only and do not alter triggers.
4. Run launcher validation and shell tests.

### Task 5: Verification

1. Run scoped rustfmt on touched Rust files.
2. Run shock candidate focused tests.
3. Build the release `shock_candidate_oos` binary.
4. Run launcher validate-only mode.
5. Inspect the diff to confirm no model, execution, freshness, or settlement gates changed.

