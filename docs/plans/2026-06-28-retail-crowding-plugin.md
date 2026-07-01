# Retail Crowding Observation Plugin Implementation Plan

> **For Claude:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task.

**Goal:** Add a dual-direction retail crowding plugin that continuously estimates long/short entry-density zones and corresponding liquidation-risk zones without affecting Alpha decisions.

**Architecture:** A pure `observation::retail_crowding` plugin consumes the stabilized liquidation map and tick volume profiles. Runtime caches its latest snapshot and emits throttled material-change reminders. Heartbeat and structured liquidity monitor expose both directions; Alpha assessment and execution remain untouched.

**Tech Stack:** Rust, serde, chrono, existing VP and estimated liquidation map contracts.

---

### Task 1: Pure dual-direction plugin

**Files:**
- Create: `src/observation/mod.rs`
- Create: `src/observation/retail_crowding.rs`
- Modify: `src/lib.rs`
- Test: `tests/retail_crowding.rs`

1. Write failing tests for long dominance, short dominance, balanced state, and missing data.
2. Implement directional scores from stable liquidation-zone strength, crowding multiplier, and directional exposure share.
3. Infer entry-density zones from VP buy/sell POC, value-area edges, and nearest HVNs.
4. Keep liquidation-risk zones separate from entry-density zones.

### Task 2: Runtime cache and structured snapshot

**Files:**
- Modify: `src/liquidity/domain/types.rs`
- Modify: `src/app.rs`
- Modify: `src/app/bootstrap.rs`
- Modify: `src/app/liquidation_map.rs`
- Test: `src/app/tests.rs`

1. Write a failing test that every realtime map refresh also caches a retail-crowding snapshot.
2. Add optional observation data to monitor serialization.
3. Populate both monitor views without changing Alpha inputs.

### Task 3: Reminder policy and display

**Files:**
- Modify: `src/app/display.rs`
- Modify: `src/app/runtime.rs`
- Test: `src/app/tests.rs`

1. Write failing tests for compact dual-direction display.
2. Write failing tests for first high-crowding reminder, dominance change, score-change threshold, and 10-second throttle.
3. Add a one-minute heartbeat summary and immediate material-change line.
4. Do not send observation reminders to Telegram or register paper trades.

### Task 4: Verification

1. Run focused plugin and app tests.
2. Run `cargo fmt --check` and `git diff --check`.
3. Run `cargo test -q`.
4. Confirm Alpha candidates, assessment, and execution code were not modified.
