# Crowd Entry Monte Carlo Readiness Implementation Plan

> **For Claude:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task.

**Goal:** Prevent one-sided or short raw trade history from terminating Crowd Entry or consuming the ten-minute contract slot, while preserving one frozen calculation per ready window.

**Architecture:** Extend the existing liquidity snapshot's raw aggTrade horizon without adding another feed. Make bilateral empirical marks part of the Monte Carlo input readiness contract, and let `ContractBook` register only `READY` estimates. Data insufficiency remains retryable before registration; an existing registered contract remains immutable.

**Tech Stack:** Rust, Tokio runtime, existing liquidity snapshot contract, deterministic Monte Carlo engine, Cargo test suite.

---

### Task 1: Bilateral input readiness

**Files:**
- Modify: `src/crowd_entry/monte_carlo_input.rs`
- Modify: `src/crowd_entry/monte_carlo.rs`

**Step 1: Write the failing input test**

Add tests whose valid trade count reaches the configured minimum but contains only one aggressor side. Assert the missing side blocker is present.

**Step 2: Run the input test and verify RED**

Run: `cargo test crowd_entry::monte_carlo_input::tests::one_sided`

Expected: FAIL because no side-specific blocker exists.

**Step 3: Implement the minimal input contract**

Count valid buy and sell marks after cleaning. Add `missing_aggressive_buy_marks` and `missing_aggressive_sell_marks` blockers when appropriate.

**Step 4: Add and run the simulation regression test**

Assert one-sided history produces `MonteCarloReadiness::NotReady`, no probability, and no `Err`. Run the focused test and expect PASS after the input change.

### Task 2: Readiness-gated contract registration

**Files:**
- Modify: `src/crowd_entry/contract.rs`

**Step 1: Replace the obsolete lifecycle test**

Write a failing test asserting `NOT_READY` creates no contract and emits no update, a later `READY` snapshot registers once, and later snapshots do not rebuild the frozen estimate.

**Step 2: Run the test and verify RED**

Run: `cargo test crowd_entry::contract::tests::not_ready_monte_carlo_waits`

Expected: FAIL because current code freezes `NOT_READY`.

**Step 3: Implement the minimal registration gate**

After building the estimate, return no updates when readiness is not `READY`. Do not mutate `states` or `registration_count`.

**Step 4: Run contract tests and verify GREEN**

Run: `cargo test crowd_entry::contract::tests`

Expected: all contract tests pass and the existing frozen-once test remains green.

### Task 3: Reuse sufficient liquidity trade history

**Files:**
- Modify: `src/liquidity/engine/snapshot.rs`

**Step 1: Write the failing horizon test**

Construct a rolling buffer with trades inside and outside 60 seconds. Assert a trade older than 2 seconds but newer than 60 seconds is exported, and a trade older than 60 seconds is not.

**Step 2: Run the test and verify RED**

Run: `cargo test liquidity::engine::snapshot::tests::recent_agg_trade_snapshot_uses_sixty_second_history`

Expected: FAIL because the current cutoff is 2 seconds.

**Step 3: Extend the existing export horizon**

Change only the raw export window constant to 60 seconds; retain the 4,096 cap and chronological ordering.

**Step 4: Run liquidity tests and verify GREEN**

Run the focused horizon test and relevant liquidity engine tests.

### Task 4: Verification and integration

**Files:**
- Verify all modified source and plan files.

**Step 1: Format**

Run: `cargo fmt --check`

**Step 2: Run focused regression tests**

Run the input, simulation, contract, runtime, and liquidity snapshot tests.

**Step 3: Run the full suite**

Run: `cargo test`

**Step 4: Build the production binary**

Run: `cargo build --release`

**Step 5: Commit and fast-forward local main**

Commit the verified narrow diff, then fast-forward the local `main` worktree. Do not touch the user's dirty primary worktree or running processes.

