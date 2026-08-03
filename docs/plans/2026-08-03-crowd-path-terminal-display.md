# Quiet Crowd Path Terminal Display Implementation Plan

> **For Claude:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task.

**Goal:** Replace the noisy Crowd Entry terminal output with one frozen decision card, four deduplicated observable path events, and one fixed-ten-minute settlement card.

**Architecture:** Pure formatters in `display.rs` render immutable snapshots. A separate per-contract display state observes real snapshots and emits each material path transition once; this state never participates in strategy scoring, Monte Carlo classification, contract registration, or settlement. Operational health messages remain edge-triggered.

**Tech Stack:** Rust, existing Crowd Entry runtime and settlement evidence, deterministic unit tests, no new process or data feed.

---

### Task 1: Path advice semantics

**Files:**
- Modify: `src/crowd_entry/path_monte_carlo.rs`

**Steps:**

1. Add failing tests for `FOLLOW`, `ABSORB_REVERSE`, `SWEEP_REVERSE`, `OPPOSITE`, and `OBSERVE` advice.
2. Verify RED with `cargo test --lib crowd_entry::path_monte_carlo::tests::advice_`.
3. Implement a pure advice selector. Require `p_primary_activation >= 0.50`; select a named mechanism only when its conditional probability reaches the configured threshold. Use `OPPOSITE` when the sum of the three reverse mechanisms reaches the threshold but no individual reverse mechanism does.
4. Verify GREEN and commit.

### Task 2: One quiet freeze card

**Files:**
- Modify: `src/crowd_entry/display.rs`

**Steps:**

1. Replace the old path-ready card assertions with failing assertions for the approved layout.
2. Verify RED with the exact display test.
3. Render direction and frozen window first; then concrete zones and current price; then unconditional touch/activation probabilities; then the four activation-conditional mechanism probabilities; then advice/reason and fixed settlement basis.
4. Keep score evidence on its own line labelled `分数，非概率`.
5. For a missing path estimate, retain a concise compatibility card without placeholder probabilities.
6. Verify all display tests and commit.

### Task 3: Four deduplicated real-path events

**Files:**
- Create: `src/crowd_entry/path_display_state.rs`
- Modify: `src/crowd_entry/mod.rs`
- Modify: `src/crowd_entry/runtime.rs`
- Modify: `src/crowd_entry/display.rs`

**Steps:**

1. Add failing state tests for entry-zone touch, direction activation, adverse-zone touch, and entry-zone reclaim.
2. Assert each event is returned once and repeated identical snapshots return no event.
3. Verify RED.
4. Implement per-contract event flags and observable accumulators from recent aggressive trades. Activation uses the frozen direction and the same 5% signed-flow threshold as simulation.
5. Add failing formatter tests requiring event time, price, zone, and flow quantities.
6. Implement one-line event formatters.
7. Feed frozen contracts and execution-grade snapshots into the display state after registration/path observation. Do not call contract registration or Monte Carlo from display state.
8. Verify path state, runtime, contract, and display tests; commit.

### Task 4: Operational message edge triggering

**Files:**
- Modify: `src/crowd_entry/runtime.rs`
- Modify: `src/crowd_entry/display.rs`

**Steps:**

1. Add failing tests proving unchanged liquidity pause, OI timeout, and identical NOT_READY blockers are silent.
2. Verify RED.
3. Extend the runtime-only display status with last OI state and last blocker set. Print only on state transition.
4. Preserve first-Ctrl-C immediate exit behavior.
5. Verify operational and process tests; commit.

### Task 5: One observable settlement card

**Files:**
- Modify: `src/crowd_entry/settlement.rs`
- Modify: `src/crowd_entry/display.rs`

**Steps:**

1. After the isolated path settlement result exists, add failing card tests for actual entry touch, actual adverse touch, reclaim, same/opposite terminal relation, and frozen mechanism probabilities.
2. Verify RED.
3. Render one card per acknowledged settlement. Never claim real institutional absorption from price-only evidence.
4. Keep legacy settlement output concise when the nested path result is absent.
5. Verify settlement/display tests and commit.

### Task 6: Verification

**Steps:**

1. Run `cargo fmt --check`.
2. Run `cargo test --lib crowd_entry`.
3. Run `cargo test --test crowd_entry_forecast_process`.
4. Run `cargo test --quiet`.
5. Run `cargo build --release`.
6. Confirm the implementation changes no Alpha/Paper/Live paths and creates no process, command, feed, or settlement lane.
