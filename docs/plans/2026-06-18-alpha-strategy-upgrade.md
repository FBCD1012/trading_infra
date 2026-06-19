# Alpha Strategy Upgrade Implementation Plan

> **For Claude:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task.

**Goal:** Replace the old grade-first display flow with alpha-rule-first shadow strategy decisions.

**Architecture:** Add a dedicated alpha engine that matches the researched rules from `FeatureSnapshot`, confirms them with live liquidity fields, builds TP/SL position plans, and records shadow logs. Keep old market structure code as fallback only.

**Tech Stack:** Rust, serde JSONL, existing Binance liquidity snapshot contracts, existing backtest alpha rules.

---

### Task 1: Alpha Engine

**Files:**
- Create: `src/alpha.rs`
- Modify: `src/lib.rs`
- Test: `tests/alpha.rs`

**Steps:**
1. Write tests for matching `R2L-HQ-PB-DEEP`, `R2L-PB-DEEP`, `R2L-ST-FAR`, and `R2S-HQ`.
2. Implement `AlphaRuleId`, `AlphaSignal`, `AlphaPositionPlan`, and `evaluate_alpha_signal`.
3. Verify alpha tests pass.

### Task 2: Liquidity Confirmation

**Files:**
- Modify: `src/alpha.rs`
- Test: `tests/alpha.rs`

**Steps:**
1. Write tests for long confirmation blocked by stale/low-confidence liquidity and sell pressure.
2. Implement `AlphaLiquidityConfirmation` using existing `data_confidence`, `is_execution_grade`, spread, CVD, depth pressure, wall quality, and spoof checks.
3. Verify alpha tests pass.

### Task 3: Strategy Integration

**Files:**
- Modify: `src/types.rs`
- Modify: `src/app.rs`
- Test: app unit tests or `tests/alpha.rs`

**Steps:**
1. Add `alpha_signal` to `MarketDecision`.
2. Attach alpha signal before old market structure context.
3. Update Chinese display so alpha match is primary.
4. Keep old structure only as fallback when no alpha matches.

### Task 4: Shadow Logs

**Files:**
- Modify: `src/config.rs`
- Modify: `src/app.rs`
- Test: app unit tests

**Steps:**
1. Add alpha shadow log path config with default `logs/alpha_shadow.jsonl`.
2. Append one JSONL record per alpha match.
3. Include rule id, feature snapshot summary, liquidity confirmation, plan, and blockers.

### Task 5: Verification

Run:

```bash
cargo fmt
cargo test
```

Then run strategy display manually with existing startup script.
