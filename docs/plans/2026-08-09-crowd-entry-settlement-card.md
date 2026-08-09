# Crowd Entry Auditable Settlement Card Implementation Plan

> **For Claude:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task.

**Goal:** Replace the ambiguous Crowd Entry Monte Carlo settlement line with a compact multi-line card that makes prediction, actual result, verdict, price movement, and Brier score directly auditable.

**Architecture:** Keep the settlement data and scoring path unchanged. Derive display-only prediction and verdict labels from the frozen final probability (falling back to raw Monte Carlo probability), then render the existing signal and settlement prices in `src/crowd_entry/display.rs`.

**Tech Stack:** Rust, built-in unit tests, Cargo formatting and test tooling.

---

### Task 1: Specify the successful DOWN prediction card

**Files:**
- Modify: `src/crowd_entry/display.rs:1888-1940`
- Test: `src/crowd_entry/display.rs` unit test `monte_carlo_settlement_card_makes_a_down_hit_auditable`

**Step 1: Write the failing test**

Change the fixture to freeze `final_up = 0.3051` and `final_down = 0.6949`, settle below the signal price, and require:

```rust
assert!(card.contains("[结算：命中]"));
assert!(card.contains("预测 DOWN 69.5% · 实际 DOWN"));
assert!(card.contains("价格 100.00 → 结算价 99.00（-1.00 / -100.00 bps）"));
assert!(card.contains("概率评分 Brier 0.0931（越低越好）"));
assert_eq!(card.lines().count(), 4);
```

Also assert that the old ambiguous `最终 UP` and `概率误差` labels are absent.

**Step 2: Run the focused test to verify RED**

Run:

```bash
cargo test monte_carlo_settlement_card_makes_a_down_hit_auditable -- --nocapture
```

Expected: FAIL because the current formatter emits a single `[结算] ... 最终 UP ...` line.

**Step 3: Implement the minimal card formatter**

In `format_monte_carlo_settlement_line`:

- Resolve the scored UP probability from `final_probability.final_up`, falling back to `monte_carlo.p_up`.
- Derive the predicted side from the larger of `p_up` and `1.0 - p_up`; treat `0.5` or missing probability as unavailable.
- Compare the predicted side with `event_direction` to produce `命中`, `失败`, `持平 · 不计输赢`, or `不可评价`.
- Calculate signed price delta and signed bps from `signal_price` and `settlement_price`.
- Join exactly four normal-result lines with `\n`.
- Preserve the existing explicit one-line invalid-late result.

The normal shape is:

```rust
format!(
    "[结算：{verdict}] {window}\n\
     预测 {prediction} · 实际 {actual}\n\
     价格 {:.2} → 结算价 {:.2}（{price_change:+.2} / {price_change_bps:+.2} bps）\n\
     概率评分 Brier {brier}（越低越好）",
    result.signal_price,
    result.settlement_price,
)
```

**Step 4: Run the focused test to verify GREEN**

Run the command from Step 2.

Expected: PASS.

### Task 2: Specify failed and non-evaluable results

**Files:**
- Modify: `src/crowd_entry/display.rs` test module
- Test: `src/crowd_entry/display.rs` unit tests

**Step 1: Write failing tests**

Add one failure fixture where frozen DOWN is followed by actual UP and require `[结算：失败]` plus `预测 DOWN 69.5% · 实际 UP`.

Add focused assertions for edge behavior:

```rust
assert!(flat_card.contains("[结算：持平 · 不计输赢]"));
assert!(missing_probability_card.contains("[结算：不可评价]"));
assert!(late_line.contains("样本无效，不计概率"));
```

**Step 2: Run the new tests to verify RED**

Run:

```bash
cargo test crowd_entry::display::tests::monte_carlo_settlement -- --nocapture
```

Expected: at least the new failure/edge assertions FAIL until all verdict branches are rendered explicitly.

**Step 3: Complete only the missing display branches**

Adjust the formatter's display-only match expressions so failure, flat, missing, and late data receive the specified labels. Do not change any settlement structs, scoring formula, target time, or price protocol.

**Step 4: Run the display tests to verify GREEN**

Run:

```bash
cargo test crowd_entry::display::tests -- --nocapture
```

Expected: PASS.

### Task 3: Verify the display-only change

**Files:**
- Verify: `src/crowd_entry/display.rs`

**Step 1: Run formatter verification**

Run:

```bash
cargo fmt --check
```

Expected: exit code 0.

**Step 2: Run the full test suite**

Run:

```bash
cargo test
```

Expected: exit code 0 with no regressions.

**Step 3: Review the final diff**

Run:

```bash
git diff -- src/crowd_entry/display.rs docs/plans/2026-08-09-crowd-entry-settlement-card.md
```

Confirm that only display formatting and focused tests changed; settlement behavior remains untouched.

**Step 4: Commit only the settlement-card files**

```bash
git add src/crowd_entry/display.rs docs/plans/2026-08-09-crowd-entry-settlement-card.md
git commit -m "fix: make crowd entry settlements auditable"
```
