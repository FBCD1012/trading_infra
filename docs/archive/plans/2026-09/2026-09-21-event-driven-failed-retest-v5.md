# Event-Driven Failed-Retest V5 Implementation Plan

> **For Claude:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task.

**Goal:** Collect causal failed-retest event chains from continuously detected trade shocks without depending on the old fixed-phase reversal candidate.

**Architecture:** Add a pure five-second event-shock detector and tracker constructor in `failed_retest_oos`. Call it once per new aggregate-trade frontier from the existing OOS process, with one active episode and a five-second seed cooldown. Preserve V3 collection and persist V5 in a new immutable ledger directory.

**Tech Stack:** Rust, serde JSONL, existing aggTrade and Dynamic Wall facts, Bash launcher contract tests.

---

### Task 1: Define the event shock seed

**Files:**
- Modify: `crates/trading-research/src/failed_retest_oos.rs`

1. Add failing tests proving a qualifying event shock does not need the old pressure predicates, flat/opposite price movement does not seed, and a seed binds causal trade IDs.
2. Run the focused library tests and confirm the new tests fail because the event seed API is absent.
3. Implement `failed_retest_event_seed.v1` detection and tracker construction from causal trade events.
4. Run the focused library tests and confirm they pass.

### Task 2: Move the runtime to continuous seeding

**Files:**
- Modify: `crates/trading-research/src/bin/shock_candidate_oos.rs`
- Modify: `crates/trading-research/src/shock_candidate_oos.rs`

1. Add failing tests for new-frontier deduplication, five-second cooldown, one-active-episode admission, V5 identity, and CLI seed counts.
2. Run the binary and display tests and confirm the expected failures.
3. Evaluate V5 seeds after each new causal trade frontier, independently of the V3 fixed phases.
4. Add cumulative seed count to the third progress line.
5. Run focused tests and confirm they pass.

### Task 3: Preserve V4 and launch V5

**Files:**
- Modify: `scripts/start_shock_candidate_oos_live.sh`
- Modify: `scripts/tests/test_shock_candidate_oos_live.sh`
- Modify: `docs/operations/shock-candidate-future-oos.md`

1. Change the sidecar default output to `logs/shock_candidate_future_oos_v5` and update the launcher contract test.
2. Keep V3 output and the frozen threshold artifact unchanged.
3. Run shell syntax, launcher contract, Rust format/check, focused tests, and the release build.
