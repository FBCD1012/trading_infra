# Deribit BTC Options Live V1 Implementation Plan

> **For Claude:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task.

**Goal:** Make Deribit the primary public BTC options research feed, collect causal 24-hour option structure and trade flow in one process, and keep Binance option artifacts isolated as historical reference data.

**Architecture:** Add Deribit-specific REST and JSON-RPC WebSocket adapters in `trading-infra`, normalize their output into the existing BTC option research contracts, and run them through a Deribit-default single-purpose binary. Store Deribit observations in a new source-specific directory with exchange and receive clocks. REST summary acts as the completeness heartbeat; WebSocket supplies trades, ticker updates, and BTC index updates. Missing or stale data remains explicitly unavailable and never becomes zero.

**Tech Stack:** Rust 2024, Tokio, reqwest, tokio-tungstenite, serde/serde_json, existing trading-infra transport and trading-research persistence.

---

### Task 1: Freeze the source boundary and Deribit wire contracts

**Files:**
- Create: `crates/trading-infra/src/deribit_options_rest.rs`
- Create: `crates/trading-infra/src/deribit_options_ws.rs`
- Modify: `crates/trading-infra/src/lib.rs`
- Test: `crates/trading-infra/tests/deribit_options_public.rs`

1. Write fixture tests for BTC-only contracts, <=24h expiry filtering, book summaries, trades, ticker notifications, index notifications, malformed values, and JSON-RPC subscription construction.
2. Run the targeted test and confirm it fails because the Deribit adapters do not exist.
3. Implement strict wire parsing with both exchange and receive timestamps and explicit source-specific errors.
4. Run the targeted test and confirm it passes.
5. Commit the adapter boundary.

### Task 2: Normalize Deribit observations without mixing Binance semantics

**Files:**
- Modify: `crates/trading-research/src/btc_options/collector.rs`
- Modify: `crates/trading-research/src/btc_options/contracts.rs`
- Test: `crates/trading-research/tests/btc_options_deribit.rs`

1. Write tests proving Deribit contracts, summaries, tickers, and trades normalize into causal BTC option observations.
2. Test that trade direction maps from aggressor side, premium uses Deribit index/underlying price correctly, unknown contracts remain unresolved, and missing Greeks/OI remain `None`.
3. Confirm the new tests fail.
4. Add Deribit merge and normalization methods while preserving Binance compatibility readers.
5. Run both Deribit and existing Binance collector tests.
6. Commit the normalization layer.

### Task 3: Add reconnect-safe Deribit live collection and bounded gap repair

**Files:**
- Modify: `crates/trading-infra/src/deribit_options_rest.rs`
- Modify: `crates/trading-infra/src/deribit_options_ws.rs`
- Create: `crates/trading-research/src/btc_options/deribit_runtime.rs`
- Modify: `crates/trading-research/src/btc_options/mod.rs`
- Test: `crates/trading-research/tests/btc_options_deribit_runtime.rs`

1. Write deterministic tests for subscription selection, no duplicate channels, stale heartbeat, reconnect cursors, and gap-backfill de-duplication.
2. Confirm the tests fail.
3. Implement a <=24h contract subscription plan: all option trades, per-contract 100ms ticker, BTC index, and a bounded near-ATM book subset.
4. Implement reconnect backoff and historical trade backfill from the last accepted exchange cursor.
5. Keep public REST polling restrained and independent from WebSocket flow.
6. Run targeted runtime tests.
7. Commit the live runtime.

### Task 4: Make the one-click BTC options command Deribit-first

**Files:**
- Modify: `crates/trading-research/src/bin/btc_options_research.rs`
- Modify: `scripts/start_btc_options_research.sh`
- Modify: `crates/trading-research/src/btc_options/display.rs`
- Test: `crates/trading-research/tests/btc_options_collector.rs`
- Test: `crates/trading-research/tests/btc_options_deribit_cli.rs`

1. Write tests for `来源=Deribit`, Beijing observation time, fixed-height terminal rendering, single-process startup, new Deribit output path, and no unrelated pipelines.
2. Confirm the tests fail.
3. Switch the default runtime to Deribit and preserve Binance only behind an explicit compatibility source flag.
4. Show source health, event age, REST heartbeat age, and persistence state without scrolling output.
5. Ensure startup builds prerequisites and cleans only its own recoverable stale lock.
6. Run CLI and dashboard tests.
7. Commit the one-click runtime.

### Task 5: Add source-isolated OOS-ready persistence

**Files:**
- Modify: `crates/trading-research/src/btc_options/persistence.rs`
- Modify: `crates/trading-research/src/btc_options/contracts.rs`
- Test: `crates/trading-research/tests/btc_options_persistence.rs`

1. Write tests for source-tagged catalogue, raw trade/ticker partitions, state recovery, de-duplication, 10-minute M2/M3 freezes, settlement-ready records, and low-disk pause behavior.
2. Confirm the tests fail.
3. Add a new Deribit run/config identity; never append Deribit rows to Binance v3 files.
4. Persist dynamic observations and frozen features with causal timestamps and missingness diagnostics.
5. Run persistence tests and commit.

### Task 6: Verification and operational smoke test

**Files:**
- Modify if required: `README.md`

1. Run `cargo fmt --check`.
2. Run Deribit adapter/runtime/CLI/persistence tests.
3. Run existing BTC options regression tests.
4. Run `cargo check --workspace` and relevant workspace tests.
5. Run the collector once against public Deribit with no trade credentials and inspect source, clocks, <=24h contract count, OI/Gamma aggregation, and output isolation.
6. Document the one-click command, output files, public-data limitations, and research-only status.
7. Use verification-before-completion, then finish the development branch without merging unless the user explicitly requests it.
