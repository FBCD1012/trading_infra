# Staircase Short Candidates Walk-Forward Implementation Plan

> **For Claude:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task.

**Goal:** Validate the two discovered staircase short candidates across calendar months and anchored walk-forward windows without searching additional rules.

**Architecture:** Reuse the state-transition event extractor and move reusable event statistics into a research helper module. A dedicated ignored test fits only the approved depth quartile on training periods, freezes it for forward periods, and writes a compact JSON artifact.

**Tech Stack:** Rust, serde, cached 1m candles, 89-day historical microstructure cache.

---

### Task 1: Reusable chronological split helpers

**Files:**
- Modify: `src/research/staircase_transition.rs`
- Test: `tests/staircase_transition.rs`

1. Write failing tests for half-open time segments and training-only quartiles.
2. Implement chronological range membership and deterministic quartile helpers.
3. Re-run focused tests.

### Task 2: Candidate-only walk-forward report

**Files:**
- Create: `tests/staircase_walk_forward_research.rs`
- Create: `artifacts/research_runs/2026-06-30-staircase-short-walk-forward-90d.json`

1. Replay state-entry events once from the existing candle and microstructure caches.
2. Report April, May, and June results for both candidates.
3. Fit the FirstBreak depth threshold on days 1-30 and evaluate days 31-60.
4. Fit it again on days 1-60 and evaluate days 61-89.
5. Apply the acceptance criteria without promoting either rule.

### Task 3: Verification

**Files:**
- Modify: `README.md`

1. Document the walk-forward research command and artifact.
2. Run focused tests and the ignored walk-forward test.
3. Run `cargo fmt --check`, `git diff --check`, and `cargo test`.
