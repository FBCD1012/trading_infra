# Shock Candidate Future OOS Implementation Plan

> **For Claude:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task.

**Goal:** Build a prospective research-only OOS ledger for the frozen BTCUSDT exhaustion/absorption candidate, with immutable 5/15/30-second inference and richer multi-scale sidecar evidence.

**Architecture:** Add a pure multi-scale feature helper beside the frozen classifier, then add a research-layer OOS state machine that consumes the existing Liquidity snapshot source, freezes phase observations, settles them five minutes later, and writes recoverable ledgers. A thin binary and owned launcher provide the operator path without adding a market connection.

**Tech Stack:** Rust, serde, existing managed CSV ledgers, existing observability and Liquidity HTTP source, shell launcher tests.

---

### Task 1: Multi-scale sidecar features

**Files:**
- Modify: `crates/trading-research/src/shock_response.rs`

1. Write a failing test for ordered 3/5/8/13/21/30/45/60-second windows.
2. Run the focused library test and verify the helper is missing.
3. Implement a generic validated window builder without changing `trade_shock_features()`.
4. Run the focused tests.

### Task 2: Prospective OOS state machine

**Files:**
- Create: `crates/trading-research/src/shock_candidate_oos.rs`
- Modify: `crates/trading-research/src/lib.rs`

1. Write failing tests for prospective phase admission, all-observation persistence, trigger identity, five-minute settlement, transport rejection, and restart recovery.
2. Implement immutable identity, candidate copy, idempotent ledgers, causal trade merge, phase freeze, settlement and report generation.
3. Verify every rejection is explicit and no missed observation is backfilled.

### Task 3: Binary, display and launcher

**Files:**
- Create: `crates/trading-research/src/bin/shock_candidate_oos.rs`
- Create: `scripts/start_shock_candidate_oos_live.sh`
- Create: `scripts/tests/test_shock_candidate_oos_live.py`
- Create: `docs/operations/shock-candidate-future-oos.md`

1. Write launcher contract tests first.
2. Add compact state-change-only terminal output and background structured Trace.
3. Reuse or own the existing Liquidity source and supervise it.
4. Validate artifact and output ownership before startup.

### Task 4: Verification

1. Run focused Rust tests and launcher tests.
2. Run formatting, affected crate checks, architecture tests and script syntax checks.
3. Verify frozen artifact hash and existing live binary hashes are unchanged.
4. Report the exact launcher and metric limitations; do not claim model quality before prospective settlements exist.
