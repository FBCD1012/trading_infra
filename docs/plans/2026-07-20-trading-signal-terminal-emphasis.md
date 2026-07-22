# Trading Signal Terminal Emphasis Implementation Plan

> **For Claude:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task.

**Goal:** Make candidate, executable, and settled trading signals immediately recognizable in terminal output while leaving decision behavior unchanged.

**Architecture:** Add small plain-text panel helpers in the existing display-owning modules, then let the existing ANSI styling pass color the semantic headers and outcomes. Keep formatting deterministic and testable without terminal color; runtime emission and strategy decisions remain unchanged.

**Tech Stack:** Rust, existing app display helpers, ANSI terminal styling, Cargo tests.

---

### Task 1: Alpha signal panels

**Files:**
- Modify: `src/app/display.rs`
- Test: `src/app/tests/display.rs`

**Step 1: Write failing tests**

Add tests asserting that a blocked Alpha renders `[候选信号]`, `执行=NO`, direction,
expectancy, and blocker; an executable long renders `[执行做多]` and `执行=YES`; an
executable short renders `[执行做空]`.

**Step 2: Verify RED**

Run: `cargo test signal_panel -- --nocapture`

Expected: FAIL because the semantic signal headers and compact panel do not exist.

**Step 3: Implement the formatter**

Refactor `format_alpha_scan_decision_cn` to prepend a stable ASCII signal panel. Derive the
header only from `alpha.execution_allowed` and the Alpha signal direction. Keep detailed
diagnostics below the panel.

**Step 4: Add ANSI styling**

Extend `style_terminal_pulse` so `[候选信号]` is bold yellow, `[执行做多]` is bold green,
and `[执行做空]` is bold red. Do not color the entire panel.

**Step 5: Verify GREEN**

Run: `cargo test signal_panel -- --nocapture`

Expected: all signal panel tests pass.

### Task 2: XPA guidance and settlement emphasis

**Files:**
- Modify: `src/app/cross_market_probability.rs`
- Test: focused tests in `src/app/cross_market_probability.rs`

**Step 1: Write failing tests**

Test that positive-edge directional research guidance renders `[候选信号][XPA-10M]`, while
`Calibrating/NoTrade` stays on the ordinary `[XPA-10M]` line. Test that settlement messages
carry `[结算WIN]`, `[结算LOSS]`, or `[观察结算]` according to outcome and action.

**Step 2: Verify RED**

Run: `cargo test xpa_signal_display -- --nocapture`

Expected: FAIL because current output has only `[XPA-10M]` and `[XPA结算]`.

**Step 3: Implement minimal semantic labels**

Update XPA formatting helpers only. Reuse recorded decision/action fields and do not change
signal creation, calibration, expectancy, pending persistence, or settlement logic.

**Step 4: Verify GREEN**

Run: `cargo test xpa_signal_display -- --nocapture`

Expected: all focused XPA display tests pass.

### Task 3: Regression verification

**Files:**
- Verify: `src/app/display.rs`
- Verify: `src/app/cross_market_probability.rs`
- Verify: `src/app/tests/display.rs`

**Step 1: Format and inspect**

Run: `cargo fmt --check`

Expected: exit 0.

**Step 2: Run display and XPA suites**

Run: `cargo test display -- --nocapture`

Run: `cargo test cross_market_probability -- --nocapture`

Expected: all pass.

**Step 3: Run the full project suite**

Run: `cargo test --quiet`

Expected: 0 failures; configured large historical tests may remain ignored.

**Step 4: Build production binary and check diff**

Run: `cargo build --release`

Run: `git diff --check`

Expected: both exit 0.

**Step 5: Operational handoff**

Do not restart running collectors automatically. Give the user the existing one-command restart
instruction so the new display takes effect when they choose to restart.
