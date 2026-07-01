# Staircase Squeeze Strategy Implementation Plan

> **For Claude:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task.

**Goal:** Add and backtest independent long-continuation and short-breakdown Alpha plugins for a rising staircase squeeze pattern.

**Architecture:** A pure feature detector produces `StaircaseSnapshot` from closed 1m candles and the existing Supertrend snapshot. Two `AlphaRule` implementations consume that feature. A cache-backed research test evaluates every minute independently of the legacy classifier and reports fixed-horizon plus TP/SL outcomes.

**Tech Stack:** Rust, existing feature engine, AlphaRegistry, serde cache, cargo tests.

---

### Task 1: Staircase feature detector

**Files:**
- Create: `src/features/staircase.rs`
- Modify: `src/features/mod.rs`
- Modify: `src/features/engine.rs`
- Modify: `src/types.rs`
- Test: `src/features/staircase.rs`

1. Write failing tests for three-push continuation, terminal breakdown, insufficient pushes, and deep invalid pullback.
2. Run focused tests and verify RED.
3. Implement local-pivot detection and `StaircaseSnapshot` generation.
4. Run focused tests and verify GREEN.

### Task 2: Two research Alpha plugins

**Files:**
- Create: `src/alpha/rules/sse_long_cont.rs`
- Create: `src/alpha/rules/sse_short_break.rs`
- Modify: `src/alpha/types.rs`
- Modify: `src/alpha/rules/mod.rs`
- Modify: `src/alpha/registry.rs`
- Modify: `src/alpha/metadata.rs`
- Modify: `src/alpha/expectancy.rs`
- Modify: `config.yaml`
- Test: `tests/alpha.rs`

1. Write failing rule-ID parsing, registry, positive-match, and blocker tests.
2. Implement both rules with neutral research metadata.
3. Register both under `alpha.research`; do not add them to live or paper.
4. Run Alpha and config tests.

### Task 3: Direct cache-backed research validation

**Files:**
- Create: `tests/staircase_research.rs`

1. Load existing `.cache/backtest/futures_BTCUSDT_PERPETUAL_1m.json` through `BacktestSeriesCache`.
2. Scan each closed candle after feature warmup and deduplicate consecutive same-rule states.
3. Report separate long/short sample counts, fixed 10-minute settlement win rate, `0.8R/-1R` first-touch results, expectancy, and half splits.
4. Keep the test ignored by default and run explicitly with `--ignored --nocapture`.

### Task 4: Verification

1. Run focused feature and Alpha tests.
2. Run the cache-backed large-sample research test.
3. Run `cargo fmt --check`, `git diff --check`, and `cargo test -q`.
4. Report actual statistics without promoting either rule.
