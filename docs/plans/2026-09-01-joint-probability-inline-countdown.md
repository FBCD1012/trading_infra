# Joint Probability Inline Countdown Implementation Plan

> **For Claude:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task.

**Goal:** Render joint-probability window countdowns as one animated terminal line without changing redirected logs or model behavior.

**Architecture:** Add a small stateful terminal renderer that separates transient window status from permanent lifecycle records. The OOS binary detects TTY output, refreshes once per second, and delegates all formatting decisions to the tested renderer.

**Tech Stack:** Rust standard I/O, `std::io::IsTerminal`, existing joint OOS records.

---

### Task 1: Lock the terminal protocol

**Files:**
- Modify: `tests/ten_minute_joint_probability_live_shadow.rs`
- Modify: `crates/trading-research/src/ten_minute_joint_probability/live_shadow.rs`

1. Add failing tests for TTY overwrite and plain redirected output.
2. Implement the minimal stateful renderer.
3. Run the focused lifecycle test.

### Task 2: Wire the OOS binary

**Files:**
- Modify: `crates/trading-research/src/bin/ten_minute_joint_probability_oos.rs`

1. Detect whether stdout is a terminal.
2. Refresh once per second and flush the rendered bytes.
3. Finish an active status line on exit.

### Task 3: Verify and publish

1. Run formatting, focused tests, launcher tests, and workspace check.
2. Build the release OOS binary.
3. Commit the isolated display change.
