# Crowd Entry Frozen Display Implementation Plan

> **For Claude:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task.

**Goal:** Print the full Crowd Entry freeze conclusion once and pin frozen heartbeats to the same probability snapshot.

**Architecture:** Keep observation probability and frozen probability separate. Derive frozen heartbeat data from `LifecycleStateV1::FormalFrozen`, and print the existing contract-card formatter when `ContractBookUpdate::Registered` is handled.

**Tech Stack:** Rust, existing Crowd Entry lifecycle/display modules, Cargo tests.

---

### Task 1: Pin heartbeat probability to lifecycle state

**Files:**
- Modify: `src/crowd_entry/runtime.rs`
- Test: `src/crowd_entry/runtime.rs`

1. Add a failing test covering the production heartbeat input selection for a frozen lifecycle with a different live probability.
2. Run the focused test and confirm it fails by returning the live probability.
3. Change heartbeat selection so observing uses the latest final probability while frozen uses the formal signal probability and frozen calibration metadata.
4. Run the focused test and confirm it passes.

### Task 2: Restore the complete freeze card at registration

**Files:**
- Modify: `src/crowd_entry/runtime.rs`
- Test: `tests/crowd_entry_forecast_process.rs`

1. Tighten the process test to require the full `[首次冻结]` card and its major sections.
2. Run the focused process test and confirm it fails because runtime no longer prints the card.
3. Print `format_contract_card_with_input` once in the `Registered` update path using the frozen contract and input diagnostics.
4. Run the focused process test and confirm it passes.

### Task 3: Regression verification

**Files:**
- No production changes.

1. Run focused Crowd Entry runtime/display/calibration tests.
2. Run `cargo fmt --check` and `git diff --check`.
3. Run the broader Crowd Entry test targets and report evidence.
