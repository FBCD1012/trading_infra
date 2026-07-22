# Polymarket Alpha Liquidity Context Implementation Plan

> **For Claude:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task.

**Goal:** Add research-only Poly probability, contract-time alignment, and liquidity-combination labels to Alpha and microstructure samples.

**Architecture:** Extend configured Polymarket assets with direction and horizon metadata. Propagate existing liquidity facts through `ResearchSampleRef`, classify Poly time/probability/direction and combined liquidity state in the normalized sidecar, and leave every live strategy path unchanged.

**Tech Stack:** Rust, Serde YAML/JSON, shared CSV writer, existing Polymarket public WebSocket, Cargo tests.

---

### Task 1: Contract metadata and time buckets

**Files:**
- Modify: `src/config.rs`
- Modify: `config.yaml`
- Test: `src/app/polymarket_context.rs`

1. Write failing tests for `Early5m`, `Partial5m`, `Late5m`, `Direct10m`, `Partial10m`, and `Late10m`.
2. Run `cargo test polymarket_time_bucket --lib` and verify failure.
3. Add asset direction, horizon, optional end time, and high-probability threshold configuration.
4. Implement remaining seconds and overlap classification.
5. Run the focused tests and verify they pass.

### Task 2: Source liquidity propagation

**Files:**
- Modify: `src/app/polymarket_context.rs`
- Modify: `src/app/alpha_context_samples.rs`
- Modify: `src/app/microstructure_samples.rs`
- Test: `src/app/alpha_context_samples.rs`
- Test: `src/app/tests/microstructure_samples.rs`

1. Write failing assertions for flow, CVD, depth, VP, and execution-grade sample references.
2. Return those fields only after the existing source sample succeeds.
3. Run focused Alpha and microstructure collector tests.

### Task 3: Probability and combined-state classifier

**Files:**
- Modify: `src/app/polymarket_context.rs`

1. Write failing tests for threshold equality, supports/conflicts Alpha, strict liquidity confirmation, absorption divergence, and late-contract suppression.
2. Implement pure classification functions.
3. Add the fields to the normalized sidecar CSV and rotate the old sidecar schema through the shared writer.
4. Run all Polymarket context tests.

### Task 4: Documentation and verification

**Files:**
- Modify: `README.md`

1. Document per-token direction/horizon configuration and research-only behavior.
2. Run `cargo fmt --check`, `git diff --check`, Bash syntax checks, and `cargo test`.
3. Confirm no service remains running and report that live Alpha behavior did not change.
