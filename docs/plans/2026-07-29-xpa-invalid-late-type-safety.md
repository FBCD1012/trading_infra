# XPA INVALID_LATE Type-Safety Implementation Plan

> **For Claude:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task.

**Goal:** Prevent every XPA-10M late settlement from carrying or displaying a synthetic outcome, directional win/loss, or realized R.

**Architecture:** Keep timing and price evidence in `GuidanceSettlement`, but represent result-bearing fields with `Option` so late observations cannot expose valid-looking results. Legacy and kernel output continue to share the same classifier, row builder, and formatter, guaranteeing equivalent `INVALID_LATE` semantics.

**Tech Stack:** Rust, serde/CSV string materialization, Cargo unit and integration tests.

---

### Task 1: Add The Screenshot Regression

**Files:**
- Modify: `src/app/cross_market_probability.rs:1510-1605`

**Step 1: Write the failing test**

Extend the late classifier and adapter cases with the observed startup-recovery shape:

```rust
let late = classify_guidance_settlement(
    signal_ts_ms,
    600,
    target_ts_ms + 17_235_411,
    64_111.20,
    64_462.80,
    MarketDirection::Short,
    5_000,
);
let message = format_settlement_message(CrossMarketAction::NoTrade, MarketDirection::Short, late);
assert!(message.contains("结果=INVALID_LATE"));
assert!(!message.contains("LOSS"));
assert!(!message.contains("EV结果"));

let fields = settlement_fields(&pending_sample(MarketDirection::Short), late, 64_462.80);
assert_eq!(fields[10], "INVALID_LATE");
assert_eq!(fields[19], "");
assert_eq!(fields[20], "");
assert_eq!(fields[21], "");
```

Change the late kernel compatibility expectation from `WIN` to
`INVALID_LATE`, while retaining `domain_event=None`.

**Step 2: Run test to verify it fails**

Run:

```bash
cargo test --lib app::cross_market_probability::tests::settlement_classification_uses_event_contract_payoff -- --exact --nocapture
cargo test --lib app::cross_market_probability::tests::kernel_adapter_preserves_up_down_flat_late_rows_messages_and_history_eligibility -- --exact --nocapture
```

Expected: FAIL because late output currently contains WIN/LOSS and a realized R.

### Task 2: Make Late Results Unrepresentable

**Files:**
- Modify: `src/app/cross_market_probability.rs:1011-1131`
- Modify: `src/app/cross_market_probability_settlement.rs:64-130`

**Step 1: Implement the minimal type change**

Change result-bearing fields to options:

```rust
pub(super) outcome: Option<EventOutcome>,
pub(super) up_win: Option<bool>,
pub(super) guidance_win: Option<bool>,
pub(super) event_result_r: Option<f64>,
```

The classifier computes those values only when `timely` is true. A late result
sets all four fields to `None`.

**Step 2: Materialize invalid output explicitly**

- `format_settlement_message` prints `结果=INVALID_LATE` and lag only for late observations.
- `outcome_label(None)` returns `INVALID_LATE`.
- CSV win/R fields use empty strings for `None`.
- Legacy calibration histories require concrete timely outcome and `up_win`.
- Kernel domain events require concrete timely outcome and `up_win`.
- Compatibility uses the shared invalid-aware outcome label.

**Step 3: Run focused tests**

Run:

```bash
cargo test --lib app::cross_market_probability::tests -- --nocapture
cargo test --test cross_market_probability -- --nocapture
cargo test --test settlement_end_to_end -- --nocapture
```

Expected: PASS with timely WIN/LOSS/FLAT unchanged and late output invalid.

### Task 3: Verify And Commit

**Files:**
- Modify: `src/app/cross_market_probability.rs`
- Modify: `src/app/cross_market_probability_settlement.rs`

**Step 1: Run repository verification**

```bash
cargo fmt --all -- --check
cargo test --quiet
git diff --check
```

Expected: all commands exit zero.

**Step 2: Review the diff**

Confirm there are no changes to Alpha thresholds, registry, pricing inputs,
execution gates, or existing CSV headers. Existing historical CSV data remains
untouched.

**Step 3: Commit**

```bash
git add src/app/cross_market_probability.rs \
  src/app/cross_market_probability_settlement.rs \
  docs/plans/2026-07-29-xpa-invalid-late-type-safety.md
git commit -m "fix: invalidate late XPA settlements"
```
