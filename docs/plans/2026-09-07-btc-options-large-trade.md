# BTC Options Large-Trade Collection Implementation Plan

> **For Claude:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task.

**Goal:** Collect, classify, persist, and display official and empirical BTC options large trades in deterministic ten-minute research summaries.

**Architecture:** Binance wire formats and transport remain in `trading-infra`; versioned facts, causal classification, aggregation, persistence, and rendering live in `trading-research`. The existing single-purpose binary composes both paths and remains research-only.

**Tech Stack:** Rust, Tokio, reqwest, tokio-tungstenite, serde, gzip JSONL, Cargo integration tests.

---

### Task 1: Parse official block trades losslessly

**Files:**
- Modify: `crates/trading-infra/src/binance_options_rest.rs`
- Modify: `crates/trading-infra/tests/binance_options_rest.rs`

1. Add a failing parser test for `id/tradeId/symbol/price/qty/quoteQty/side/time` and BTC filtering.
2. Run the focused infra test and confirm it fails because the parser/API is absent.
3. Add `OptionBlockTradeWire`, its parser, and `fetch_block_trades(limit)` with a validated 1..=500 limit.
4. Run the focused test and confirm it passes.

### Task 2: Define validated trade facts and causal classifier

**Files:**
- Modify: `crates/trading-research/src/btc_options/contracts.rs`
- Create: `crates/trading-research/src/btc_options/large_trades.rs`
- Modify: `crates/trading-research/src/btc_options/mod.rs`
- Create: `crates/trading-research/tests/btc_options_large_trades.rs`

1. Write failing tests for validation, dedupe, official blocks, sparse-history `Unresolved`, and prior-only rolling Q99 classification.
2. Run the focused research test and observe the missing API failure.
3. Implement versioned source/classification/reason enums, raw trade fact, policy, bucket key, bounded rolling histories, and classifier.
4. Run the focused tests until green without weakening assertions.

### Task 3: Aggregate deterministic ten-minute summaries

**Files:**
- Modify: `crates/trading-research/src/btc_options/large_trades.rs`
- Modify: `crates/trading-research/tests/btc_options_large_trades.rs`

1. Add failing tests for exact window boundaries, official/empirical counts, CALL/PUT side counts, premium sums, and missing-delta neutrality.
2. Verify the tests fail for missing aggregation.
3. Implement incremental window aggregation and finalized summary emission.
4. Verify focused tests pass.

### Task 4: Persist raw facts and summaries

**Files:**
- Modify: `crates/trading-research/src/btc_options/persistence.rs`
- Modify: `crates/trading-research/tests/btc_options_persistence.rs`

1. Add failing tests for gzip raw rows, append-only summaries, state counters, dedupe-safe restart state, and low-disk pause.
2. Run tests and confirm the expected failures.
3. Add append APIs and recorder state fields with backward-compatible serde defaults.
4. Run persistence tests until green.

### Task 5: Compose live trade and block collection

**Files:**
- Modify: `crates/trading-research/src/bin/btc_options_research.rs`
- Modify: `crates/trading-research/tests/btc_options_collector.rs`
- Modify: `scripts/start_btc_options_research.sh`

1. Add failing composition tests proving the launcher remains single-purpose and exposes threshold/polling arguments.
2. Verify failures before implementation.
3. Start the existing `BTC@trade` WebSocket with bounded reconnect, poll official blocks, normalize both sources, classify in exchange-time order, persist facts, and finalize ten-minute windows.
4. Include all behavior-changing settings in `config_hash`; keep low-disk behavior nonfatal.
5. Run collector and launcher tests until green.

### Task 6: Render operator-visible counts

**Files:**
- Modify: `crates/trading-research/src/btc_options/display.rs`
- Modify: `crates/trading-research/tests/btc_options_collector.rs`

1. Add a failing renderer test for block count, empirical count, premium, CALL/PUT sides, and delta notional, while rejecting trading instructions.
2. Implement a compact in-place ten-minute large-trade fragment.
3. Run the focused test and confirm it passes.

### Task 7: Full verification

1. Run `cargo fmt --check`.
2. Run focused `trading-infra` and `trading-research` BTC options tests.
3. Run `cargo check --workspace`.
4. Run `cargo test --workspace` and launcher contract tests.
5. Inspect `git diff --check` and `git status --short`; preserve unrelated artifacts.
