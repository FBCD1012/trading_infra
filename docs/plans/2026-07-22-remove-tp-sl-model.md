# Remove TP/SL Model Implementation Plan

> **For Claude:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task.

**Goal:** Remove the TP/SL first-touch research model from the fixed-expiry event-contract system.

**Architecture:** Delete the isolated `trade_sim` module and remove every executable entry point that
can invoke it. Preserve the direction backtest and all fixed-600-second settlement paths, while
updating current operator-facing documentation and monitoring output to fixed-expiry terminology.

**Tech Stack:** Rust, Clap, Cargo tests, Bash/Ruby monitoring script.

---

### Task 1: Lock the CLI boundary

**Files:**
- Modify: `src/main/tests.rs`

1. Replace tests that accept TP/SL commands with tests that require Clap to reject them.
2. Run the focused binary tests and confirm they fail against the current CLI.

### Task 2: Remove executable TP/SL paths

**Files:**
- Modify: `src/main/cli.rs`
- Modify: `src/main/dispatch.rs`
- Modify: `src/main.rs`

1. Remove `TradeSim`, `TradeSimGrid`, and TP/SL ruleset modes and arguments.
2. Keep `ruleset validate` as direction/fixed-horizon validation.
3. Run focused binary tests and confirm they pass.

### Task 3: Remove the model implementation

**Files:**
- Modify: `src/lib.rs`
- Delete: `src/trade_sim.rs`
- Delete: `src/trade_sim/context.rs`
- Delete: `src/trade_sim/report.rs`
- Delete: `src/trade_sim/simulator.rs`
- Delete: `src/trade_sim/types.rs`
- Delete: `src/trade_sim/validation.rs`
- Delete: `tests/trade_sim.rs`

1. Remove the public module export and implementation files.
2. Run `cargo test --no-run` to catch any remaining compile-time references.

### Task 4: Update current operator surfaces

**Files:**
- Modify: `README.md`
- Modify: `scripts/tail_strategy_analysis.sh`

1. Remove current TP/SL commands from the README.
2. Render Alpha plans as entry reference, observation zone, and fixed 600-second expiry.
3. Leave historical research documents unchanged and clearly historical.

### Task 5: Remove hidden TP/SL semantics

**Files:**
- Modify: `src/research/staircase_transition.rs`
- Modify: `tests/staircase_transition.rs`
- Modify: `tests/staircase_transition_research.rs`
- Modify: `tests/staircase_research.rs`
- Modify: `src/alpha/types.rs`
- Modify: `src/alpha/rule.rs`
- Modify: `src/config/strategy.rs`
- Modify: `src/app/paper.rs`
- Modify: `src/app/paper_csv.rs`
- Modify: `src/risk_report.rs`

1. Remove first-touch outcomes and stop grids from staircase research.
2. Remove per-rule risk, payout, and hold fields from Alpha signals and configuration.
3. Store excursion diagnostics in bps and use only fixed event-contract R for realized P&L.
4. Increment the expectancy-source version so old and new Alpha context rows remain separable.

### Task 6: Verify the repository

1. Run `cargo fmt --check`.
2. Run `cargo test`.
3. Run `git diff --check`.
4. Run `cargo build --release`.
