# Liquidity Score Confirmation Implementation Plan

> **For Claude:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task.

**Goal:** Replace the Alpha liquidity confirmation hard dependency on rare visible order-book walls with a direction-aware liquidity score.

**Architecture:** Keep the existing Alpha signal layer unchanged. Refactor `confirm_alpha_liquidity` so `DataConfidence::High` and execution-grade freshness remain hard requirements, while CVD, depth pressure, visible regional liquidity, spread, and wall quality contribute to a 0-100 liquidity score. Missing supportive walls become neutral notes instead of blockers.

**Tech Stack:** Rust, existing liquidity snapshot types, existing unit tests in `tests/alpha.rs`.

---

### Task 1: Add Failing Tests

**Files:**
- Modify: `tests/alpha.rs`

**Steps:**
1. Add a test where a short Alpha has no wall events, but high confidence, execution-grade data, CVD down, and ask-side regional liquidity. Expected: liquidity confirmation succeeds or at least does not include `supportive wall confirmation missing`.
2. Add a test where execution-grade is false. Expected: confirmation remains false.
3. Add a test where a suspect spoof wall exists. Expected: score is reduced and blocker remains present.

### Task 2: Implement Liquidity Score

**Files:**
- Modify: `src/alpha.rs`
- Possibly modify: `src/types.rs` if shared structs need score fields

**Steps:**
1. Add `score: u32` and `notes: Vec<String>` to `AlphaLiquidityConfirmation`.
2. Compute score from high confidence, execution grade, CVD, depth pressure, regional liquidity imbalance, spread, and wall quality.
3. Treat missing wall as note only.
4. Confirm when hard requirements pass and score is at least 60.

### Task 3: Display and CSV Compatibility

**Files:**
- Modify: `src/app.rs`

**Steps:**
1. Include liquidity score in paper CSV entry reason or liquidity summary if available.
2. Keep old CSV schema stable.
3. Ensure compact mode still avoids large JSON fields.

### Task 4: Verify

**Commands:**

```bash
cargo test --test alpha
cargo test
```

