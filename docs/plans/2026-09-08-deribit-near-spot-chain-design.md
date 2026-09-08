# Deribit Near-Spot Option Chain Implementation Plan

> **For Claude:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task.

**Goal:** Show the BTC option strikes closest to spot for the nearest expiry, the next expiry, and the combined next-24-hour view without altering trading behaviour.

**Architecture:** A pure projection groups fresh, valid Deribit quotes by expiry and strike, selects the two nearest expiry terms, then centers each ladder on the actual listed strike nearest to spot. The terminal renders full Call/Put rows; Telegram only carries ATM plus the strongest nearby upper/lower levels. The pre-existing 24-hour aggregate stays separate.

**Tech Stack:** Rust, existing `trading-research::btc_options` modules, serde and cargo tests.

---

### Task 1: Pure near-spot chain projection

**Files:**
- Modify: `crates/trading-research/src/btc_options/analysis.rs`
- Modify: `crates/trading-research/src/btc_options/collector.rs`
- Test: `crates/trading-research/tests/btc_options_analysis.rs`

Implemented and verified: future valid quotes are grouped by expiry and strike, the first two expiry terms are selected, and the real ATM plus five available strike levels either side are returned with separate Call/Put quote facts.

### Task 2: Terminal presentation

**Files:**
- Modify: `crates/trading-research/src/btc_options/display.rs`
- Modify: `crates/trading-research/src/bin/btc_options_deribit_research.rs`
- Test: `crates/trading-research/tests/btc_options_display.rs`

Implemented and verified: the Deribit terminal shows a separate 24-hour aggregate then nearest and next-expiry tables with `strike | Call bid/ask IV mark OI | Put bid/ask IV mark OI` and ATM marking.

### Task 3: Telegram summary

**Files:**
- Modify: `crates/trading-research/src/btc_options/telegram.rs`
- Test: `crates/trading-research/tests/btc_options_telegram.rs`

Implemented and verified: the periodic Telegram text keeps its ten-minute cadence and large-trade alerts, while adding nearest-expiry ATM and nearby upper/lower high-OI levels without sending a full terminal table.

### Task 4: Verification

Run:

```bash
cargo fmt --all -- --check
cargo test -p trading-research --test btc_options_analysis --test btc_options_display --test btc_options_telegram --test btc_options_deribit_cli
cargo check -p trading-research --bin btc_options_deribit_research
cargo build --release -p trading-research --bin btc_options_deribit_research
git diff --check
```
