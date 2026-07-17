# Heartbeat Direction And Stream Fix Implementation Plan

> **For Claude:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task.

**Goal:** Stop presenting the K-line regime as the ten-minute strategy direction, reject contradictory breakout labels, and preserve UTF-8 liquidity events split across HTTP chunks.

**Architecture:** Keep market-regime calculation in `features`, strategy decision ownership in `state/app`, and stream framing in `app/liquidity_events`. The heartbeat receives a compact snapshot of the latest evaluated decision instead of retaining another full liquidity-heavy `MarketDecision`.

**Tech Stack:** Rust, Tokio, Reqwest streaming, Serde JSON, built-in Cargo tests.

---

### Task 1: Contradictory market regime

**Files:**
- Modify: `src/features/regime.rs`
- Modify: `src/features/engine.rs`

1. Add a failing regression test for a stale long Supertrend/CUSUM-up background while the live ten-minute window is down at least 5 bps.
2. Pass the live event-window return into the regime builder.
3. Classify strong background/window disagreement as `Range`, cap confidence, and record a conflict reason.
4. Require current price confirmation before emitting `Breakout` or `Breakdown`.

### Task 2: Heartbeat semantics

**Files:**
- Modify: `src/app.rs`
- Modify: `src/app/bootstrap.rs`
- Modify: `src/app/scan.rs`
- Modify: `src/app/runtime.rs`
- Modify: `src/app/display.rs`
- Modify: `src/app/tests/display.rs`
- Modify: `src/app/tests/helpers.rs`

1. Add a failing display test that rejects the ambiguous `市场/方向` pair.
2. Store a compact latest-decision snapshot after hysteresis.
3. Display separate `K线背景`, `背景偏向`, configurable event-window decision, and Alpha status.

### Task 3: UTF-8 event framing

**Files:**
- Modify: `src/app/liquidity_events.rs`

1. Add a failing test where a Chinese character is split between two byte chunks.
2. Buffer raw bytes, split only on newline bytes, then decode each complete frame.
3. Preserve JSON parsing errors for genuinely invalid complete frames.

### Task 4: Verification

1. Run focused feature, display, and liquidity-event tests.
2. Run `cargo fmt --check`.
3. Run `cargo test` and report any unrelated pre-existing failure separately.
