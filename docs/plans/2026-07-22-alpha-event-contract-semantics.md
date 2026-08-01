# Alpha Event-Contract Semantics Implementation Plan

> **For Claude:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task.

**Goal:** Correct Alpha expectancy math and prevent ranking heuristics or TP/SL presentation from masquerading as fixed-horizon event-contract performance.

**Architecture:** Keep rule matching intact. Derive reference EV from the shared event payoff, isolate heuristic changes to candidate score, and make the runtime presentation explicitly fixed-horizon.

**Tech Stack:** Rust, Cargo tests, existing `EventContractPayoff`, terminal display tests.

---

### Task 1: Lock the payoff invariant

**Files:**
- Modify: `src/alpha/metadata.rs`

1. Add a failing test that checks every rule's EV against `EventContractPayoff::standard().expectancy_r(win_rate)`.
2. Run the focused metadata test and confirm it fails on the inconsistent constants.
3. Remove duplicated EV constants and derive EV from the shared payoff.
4. Run the focused test and confirm it passes.

### Task 2: Isolate heuristic ranking from reported expectancy

**Files:**
- Modify: `src/alpha/expectancy.rs`
- Test: `src/alpha/expectancy.rs`

1. Add a failing test proving liquidity confirmation preserves reference win rate and EV.
2. Replace EV/win-rate mutations with bounded score deltas.
3. Keep candidate selection behavior based on score and liquidity confirmation.
4. Run focused Alpha tests.

### Task 3: Present fixed-horizon event semantics

**Files:**
- Modify: `src/app/display.rs`
- Test: `src/app/tests/display.rs`

1. Add a failing display test rejecting stop-loss/take-profit wording.
2. Render reference entry, ten-minute expiry, reference prior, and research rank.
3. Run focused display tests.

### Task 4: Verify the repository

**Files:**
- Modify: `src/app/alpha_context_samples.rs`
- Modify: `src/app/paper.rs`
- Modify: `src/app/paper_csv.rs`

1. Add an expectancy-source column to Alpha context and paper CSV schemas.
2. Mark new rows `reference-prior-fixed-payoff-v1` and restored legacy pending rows `legacy-heuristic-v0`.
3. Verify incompatible active CSVs use the existing schema-rotation path.

### Task 5: Verify the repository

1. Run `cargo fmt --check`.
2. Run `cargo test`.
3. Confirm no Alpha matcher, paper settlement, collector, or live execution gate changed.
