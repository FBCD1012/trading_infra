# MSR-REV-LONG Implementation Plan

> **For Claude:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task.

**Goal:** Add the extracted microstructure reversal candidate as a realtime research and ten-minute paper Alpha without promoting it to Live.

**Architecture:** Enrich the shared realtime microstructure feature snapshot from the liquidity API, evaluate a dedicated `AlphaRule`, and use the existing paper registration and settlement path. Add a rule-specific liquidity interpretation because counter-directional CVD is the premise of this reversal rule.

**Tech Stack:** Rust, serde, existing AlphaRegistry, existing liquidity snapshots, Cargo tests.

---

### Task 1: Define the rule contract

**Files:**
- Modify: `src/alpha/types.rs`
- Modify: `src/alpha/metadata.rs`
- Modify: `src/alpha/registry.rs`
- Modify: `src/alpha/rules/mod.rs`
- Create: `src/alpha/rules/msr_rev_long.rs`
- Test: `tests/alpha.rs`

1. Write tests for ID parsing, registry construction, exact matching, and mismatch blockers.
2. Run the focused tests and verify they fail because the rule is absent.
3. Add `MsrRevLong`, metadata `0.635/+0.143R`, registry construction, and the exact matcher.
4. Run the focused tests and verify they pass.

### Task 2: Expose realtime microstructure context

**Files:**
- Modify: `src/types.rs`
- Modify: `src/app/microstructure.rs`
- Test: `src/app/microstructure.rs`

1. Extend the adapter test to require flow state, VP position, 60-second volatility, data confidence, execution grade, and latency.
2. Run the focused test and verify it fails on missing fields.
3. Populate the fields from `LiquidityApiSnapshotV1` without recomputing market facts.
4. Run the focused test and verify it passes.

### Task 3: Preserve reversal semantics in confirmation

**Files:**
- Modify: `src/alpha/liquidity.rs`
- Modify: `src/alpha/expectancy.rs`
- Test: `tests/alpha.rs`

1. Write a test proving down CVD and mixed depth confirm this Long reversal rule.
2. Run it and verify the generic long confirmation rejects the candidate.
3. Add a rule-specific confirmation and expectancy branch while leaving all other rules unchanged.
4. Run the focused tests and verify they pass.

### Task 4: Enable Paper but isolate Live

**Files:**
- Modify: `config.yaml`
- Modify: `src/app/paper_registration.rs`
- Test: `tests/alpha.rs`
- Test: `src/app/tests/paper.rs`

1. Write tests for Paper stage, absence from Live, ten-minute hold, and the named paper-grade exception.
2. Run them and verify they fail.
3. Add `MSR-REV-LONG` to `alpha.paper`, its rule overrides, and the narrow registration exception.
4. Run focused tests and verify they pass.

### Task 5: Verify the system

**Files:**
- No production changes expected.

1. Run `cargo fmt --check`.
2. Run focused Alpha and paper tests.
3. Run `cargo test`.
4. Confirm `config.yaml` contains the rule only under Paper and research output continues to use the existing 600-second markout path.
