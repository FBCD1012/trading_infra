# Crowd Entry Settlement Display Implementation Plan

> **For Claude:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task.

**Goal:** Make the Crowd Entry fixed-settlement card report the ten-minute directional result and explicit prediction hit or failure without mixing in path-mechanism research.

**Architecture:** Keep settlement calculation and persisted schemas unchanged. Modify only the terminal formatter in `src/crowd_entry/display.rs`, using the frozen Monte Carlo UP/DOWN probability to identify the recommended direction and the settled event direction to determine hit, failure, or not evaluable.

**Tech Stack:** Rust, existing Crowd Entry display types, built-in Rust test framework.

---

### Task 1: Lock the primary settlement display contract

**Files:**
- Modify: `src/crowd_entry/display.rs`

**Step 1: Write the failing regression test**

Update the existing Crowd Entry path-settlement card test so a frozen DOWN recommendation and an actual UP result must include:

```text
建议方向       DOWN
实际方向       UP
预测结果       失败
价格变化       +3.40 USDT · +0.52 bps
结算取价       延迟554ms · first-post-boundary-agg-trade.v1
```

The test must also reject the old path-heavy primary fields:

```text
真实路径
二维结算
冻结顺势路径
冻结反向路径
结果核对
```

**Step 2: Run the focused test and verify RED**

Run:

```bash
cargo test crowd_path_settlement_card --lib
```

Expected: FAIL because the current card still emits path-mechanism fields and does not emit the explicit directional verdict.

**Step 3: Implement the minimal formatter change**

In `format_crowd_path_settlement_card`:

- derive the recommendation from `p_up` versus `p_down`;
- compare it with `event_direction`;
- format the signed USDT and basis-point move from `window_open_price` to `settlement_price`;
- show settlement lag and `price_protocol`;
- remove path-mechanism and zone-observation lines from this primary card.

Do not change settlement resolution, Monte Carlo, lifecycle, CSV schemas, or persisted path observations.

**Step 4: Run focused tests and verify GREEN**

Run:

```bash
cargo test crowd_path_settlement_card --lib
cargo test crowd_entry::display::tests --lib
```

Expected: all selected tests PASS.

### Task 2: Verify display-only scope

**Files:**
- Verify: `src/crowd_entry/display.rs`

**Step 1: Format and inspect the diff**

Run:

```bash
cargo fmt --check
git diff --check
git diff -- src/crowd_entry/display.rs
```

Expected: only display formatting and its regression tests changed.

**Step 2: Run Crowd Entry tests**

Run:

```bash
cargo test crowd_entry --lib
```

Expected: all Crowd Entry tests PASS.

**Step 3: Build the main release binary**

Run:

```bash
cargo build --release
```

Expected: release build succeeds at `/Users/dongqing/trading_system/target/release/trading_system`.

**Step 4: Commit on main**

```bash
git add src/crowd_entry/display.rs docs/plans/2026-08-08-crowd-entry-settlement-display.md
git commit -m "fix: clarify Crowd Entry fixed settlement"
```
