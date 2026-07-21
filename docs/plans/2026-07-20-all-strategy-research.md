# All-Strategy Realtime Research Implementation Plan

> **For Claude:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task.

**Goal:** Collect fixed ten-minute outcomes for all realtime Alpha rules while preserving Live/Paper/Research isolation and continuously analyzing order-book patterns.

**Architecture:** Add an all-stage registry evaluation path used only for candidate collection. Keep active signal selection and stage-filtered liquidity decisions unchanged. Compose the existing supervised runtime and report watchers in one operational script.

**Tech Stack:** Rust, Bash, AlphaRegistry, AlphaContextSampleCollector, existing compressed report commands.

---

### Task 1: Evaluate every configured rule

**Files:**
- Modify: `src/alpha/registry.rs`
- Modify: `src/alpha/mod.rs`
- Modify: `src/state/classifier.rs`
- Test: `tests/alpha.rs`

1. Write a failing test that requires the all-stage registry to contain all configured IDs exactly once.
2. Add `all_from_config` and `evaluate_all_alpha_candidates_with_config`.
3. Use the all-stage function for `MarketDecision.alpha_candidates` only.
4. Keep `evaluate_alpha_signal_with_config` unchanged.

### Task 2: Add the unified research launcher

**Files:**
- Create: `scripts/start_all_strategy_research.sh`
- Modify: `tests/start_services_script.rs`

1. Write a failing script contract test.
2. Start the supervised clean runtime and wait for liquidity health.
3. Start `test_alpha_strategies.sh` with `SELECTED_ONLY=0`.
4. Start `watch_microstructure_edge.sh` with contiguous two-hour windows.
5. Add cleanup and child supervision.

### Task 3: Verify and run

1. Run focused Alpha and script tests.
2. Run `cargo fmt --check && cargo test`.
3. Start the unified research launcher.
4. Verify the health endpoint and output file modification times.
