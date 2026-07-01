# Staircase State Transition Research Implementation Plan

> **For Claude:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task.

**Goal:** Build a research-only staircase lifecycle detector and identify which state transitions have stable 10-minute directional or first-touch Alpha when conditioned on historical CVD, OI, and near-book depth changes.

**Architecture:** A pure state machine consumes existing `StaircaseSnapshot`, candles, and historical microstructure records. A separate event extractor records state-entry events with causal lookback features and forward labels. An ignored research test performs fixed 60-day discovery and 29-day validation and writes a reproducible JSON artifact.

**Tech Stack:** Rust, serde, existing staircase feature detector, `HistoricalMicrostructureCache`, cache-backed research tests.

---

### Task 1: Staircase lifecycle state machine

**Files:**
- Create: `src/research/staircase_transition.rs`
- Modify: `src/research/mod.rs`
- Test: `tests/staircase_transition.rs`

1. Write failing tests for formation, acceleration, exhaustion, first break, retest, and second confirmation.
2. Run `cargo test --test staircase_transition` and verify missing API failure.
3. Implement `StaircaseLifecycleState`, `StaircaseTransitionInput`, and stateful `StaircaseTransitionDetector`.
4. Ensure only state changes set `entered=true`; repeated states do not create events.
5. Re-run focused tests.

### Task 2: Causal event-window features

**Files:**
- Modify: `src/research/microstructure.rs`
- Modify: `src/research/staircase_transition.rs`
- Test: `tests/staircase_transition.rs`

1. Write failing tests proving T features cannot read T+1 records.
2. Add window summaries for CVD 3m/5m slope and acceleration, OI change bps/regime, depth level/change/flip, and optional liquidation support.
3. Require explicit coverage per derived value and retain `None` for unavailable sources.
4. Re-run focused tests.

### Task 3: Dual event labels

**Files:**
- Modify: `src/research/staircase_transition.rs`
- Test: `tests/staircase_transition.rs`

1. Write failing tests for long/short fixed 10m settlement.
2. Write failing tests for `+0.8R before -1R`, including conservative same-candle ties.
3. Implement `TransitionEventLabel` without changing production trade simulation.
4. Re-run focused tests.

### Task 4: 60/29-day state and factor research

**Files:**
- Create: `tests/staircase_transition_research.rs`
- Create: `artifacts/research_runs/2026-06-30-staircase-state-transition-90d.json`

1. Load 500k candles and the 89-day microstructure cache.
2. Replay lifecycle state minute by minute and emit only state-entry events.
3. Report every state/direction baseline before factor conditioning.
4. Build discovery-only quantile buckets for CVD, OI, and depth changes.
5. Apply selected discovery buckets unchanged to the final 29-day validation period.
6. Report sample count, fixed 10m win rate, first-touch expectancy, coverage, and discovery/validation direction consistency.
7. Do not promote any strategy or modify `config.yaml`.

### Task 5: Verification and documentation

**Files:**
- Modify: `README.md`

1. Document the state-transition research command and artifact.
2. Run focused transition and microstructure tests.
3. Run the ignored state-transition research test with `--nocapture`.
4. Run `cargo fmt --check`, `git diff --check`, and `cargo test`.
5. Report actual results and explicitly retain all candidates as research unless evidence meets the design thresholds.
