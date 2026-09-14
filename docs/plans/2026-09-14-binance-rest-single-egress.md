# Binance REST Single Egress Implementation Plan

> **For Claude:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task.

**Goal:** Force all live and research Binance REST traffic through one local gateway, persist 429/418 cooldowns across restarts, and make every request attributable without changing market-data or model semantics.

**Architecture:** `trading-infra` owns the REST access contract, local gateway protocol, scheduler, cache, cooldown persistence, and audit counters. Runtime and research binaries receive a required gateway endpoint from one supervised launcher; high-frequency facts remain on WebSocket. Direct live Futures REST becomes unavailable outside explicit test-only code, while public archive backfills remain separate.

**Tech Stack:** Rust, Tokio, Axum, Reqwest, Serde, Bash launcher tests, Cargo workspace tests.

---

### Task 1: Make production Binance REST fail closed without a local gateway

**Files:**
- Modify: `crates/trading-infra/src/binance_rest.rs`
- Modify: `crates/trading-infra/src/backtest_data.rs`
- Modify: `crates/trading-runtime/src/app/bootstrap.rs`
- Modify: `crates/trading-runtime/src/liquidity/engine/bootstrap.rs`
- Modify: `crates/trading-runtime/src/liquidity_driver.rs`
- Test: `crates/trading-infra/tests/binance_rest_gateway_service.rs`
- Test: `crates/trading-runtime/src/config/tests.rs`

**Step 1: Write the failing tests**

Add tests proving that a production client without `BINANCE_REST_GATEWAY_URL` returns a configuration error before opening an upstream connection, while an explicit test-only direct client can still target a local fake server.

**Step 2: Run the focused tests and verify RED**

Run: `cargo test -p trading-infra binance_rest_gateway_service -- --nocapture`

Expected: FAIL because `BinanceRestClient` currently falls back to direct Binance REST.

**Step 3: Implement the minimal access contract**

Introduce explicit constructors such as `gateway_required(...) -> anyhow::Result<Self>` and a test-only direct constructor. Remove implicit direct fallback from production constructors. Migrate runtime and recent-backtest callers to propagate the configuration error.

**Step 4: Run focused tests and verify GREEN**

Run: `cargo test -p trading-infra binance_rest_gateway_service -- --nocapture`

Expected: PASS.

**Step 5: Commit**

```bash
git add crates/trading-infra/src/binance_rest.rs crates/trading-infra/src/backtest_data.rs crates/trading-runtime/src/app/bootstrap.rs crates/trading-runtime/src/liquidity/engine/bootstrap.rs crates/trading-runtime/src/liquidity_driver.rs crates/trading-infra/tests/binance_rest_gateway_service.rs crates/trading-runtime/src/config/tests.rs
git commit -m "fix(infra): require local Binance REST gateway"
```

### Task 2: Persist 429/418 cooldown across gateway restarts

**Files:**
- Modify: `crates/trading-infra/src/binance_rest_gateway.rs`
- Modify: `crates/trading-infra/src/bin/binance_rest_gateway.rs`
- Test: `crates/trading-infra/tests/binance_rest_gateway.rs`
- Test: `crates/trading-infra/tests/binance_rest_gateway_service.rs`

**Step 1: Write the failing tests**

Add a temporary-state-file test that records an HTTP 418 cooldown, destroys the gateway, constructs a new gateway with the same state path, and proves no upstream request occurs before the persisted deadline. Add corrupt-state coverage proving the gateway fails conservatively and reports the error.

**Step 2: Run the focused tests and verify RED**

Run: `cargo test -p trading-infra binance_rest_gateway -- --nocapture`

Expected: FAIL because cooldown state is currently memory-only.

**Step 3: Implement atomic cooldown persistence**

Persist protocol version, cooldown reason, first observation time, and deadline using write-then-rename. Load before binding the HTTP service. Do not persist caches or queue contents. Expired valid state may be cleared; malformed state activates a conservative local cooldown and remains visible in status.

**Step 4: Run focused tests and verify GREEN**

Run: `cargo test -p trading-infra binance_rest_gateway -- --nocapture`

Expected: PASS.

**Step 5: Commit**

```bash
git add crates/trading-infra/src/binance_rest_gateway.rs crates/trading-infra/src/bin/binance_rest_gateway.rs crates/trading-infra/tests/binance_rest_gateway.rs crates/trading-infra/tests/binance_rest_gateway_service.rs
git commit -m "fix(infra): persist Binance REST cooldown"
```

### Task 3: Add caller identity and request attribution

**Files:**
- Modify: `crates/trading-infra/src/binance_rest_gateway_service.rs`
- Modify: `crates/trading-infra/src/binance_rest_gateway.rs`
- Modify: `crates/trading-infra/src/binance_rest.rs`
- Test: `crates/trading-infra/tests/binance_rest_gateway_service.rs`

**Step 1: Write the failing tests**

Extend local requests with `caller_id`. Test accepted caller validation, backward-compatible defaulting for old local clients, cache/coalescing attribution, and `/v1/status` aggregates for upstream requests, cache hits, consumed weight, 429s, and 418s.

**Step 2: Run the focused test and verify RED**

Run: `cargo test -p trading-infra --test binance_rest_gateway_service -- --nocapture`

Expected: FAIL because the protocol and status currently contain no caller attribution.

**Step 3: Implement minimal audit counters**

Add a validated, bounded caller identifier to `LocalGatewayRequest`; do not accept arbitrary labels in logs. Track counters in memory by caller and `RestRequestClass`. Never record credentials or unrestricted query values.

**Step 4: Run focused test and verify GREEN**

Run: `cargo test -p trading-infra --test binance_rest_gateway_service -- --nocapture`

Expected: PASS.

**Step 5: Commit**

```bash
git add crates/trading-infra/src/binance_rest_gateway_service.rs crates/trading-infra/src/binance_rest_gateway.rs crates/trading-infra/src/binance_rest.rs crates/trading-infra/tests/binance_rest_gateway_service.rs
git commit -m "feat(infra): attribute shared Binance REST traffic"
```

### Task 4: Track Binance's real reported request weight

**Files:**
- Modify: `crates/trading-infra/src/binance_rest_gateway.rs`
- Test: `crates/trading-infra/tests/binance_rest_gateway.rs`
- Test: `crates/trading-infra/tests/binance_rest_gateway_service.rs`

**Step 1: Write the failing tests**

Return controlled `X-MBX-USED-WEIGHT-1M` headers from the fake upstream. Prove the gateway raises its observed usage to the reported value, never lowers usage from an older response, and stops before the configured safety ceiling.

**Step 2: Run the focused tests and verify RED**

Run: `cargo test -p trading-infra binance_rest_gateway -- --nocapture`

Expected: FAIL because only local estimated weight is currently tracked.

**Step 3: Implement response-header reconciliation**

Parse supported Binance weight headers, retain the maximum for the active interval, expose estimated and reported values separately, and gate on the stricter value. Keep the configured ceiling conservative and typed.

**Step 4: Run focused tests and verify GREEN**

Run: `cargo test -p trading-infra binance_rest_gateway -- --nocapture`

Expected: PASS.

**Step 5: Commit**

```bash
git add crates/trading-infra/src/binance_rest_gateway.rs crates/trading-infra/tests/binance_rest_gateway.rs crates/trading-infra/tests/binance_rest_gateway_service.rs
git commit -m "fix(infra): honor Binance reported request weight"
```

### Task 5: Centralize gateway lifecycle for all live/research launchers

**Files:**
- Create: `scripts/lib/binance_rest_gateway.sh`
- Modify: `scripts/start_binance_rest_gateway.sh`
- Modify: `scripts/start_ten_minute_path_structure_live.sh`
- Modify: `scripts/start_clean_research.sh`
- Modify: `scripts/start_research_supervised.sh`
- Modify: `scripts/start_all_strategy_research.sh`
- Modify: `scripts/start_all_research.sh`
- Test: `scripts/tests/test_start_binance_rest_gateway.sh`
- Test: `tests/start_services_script.rs`

**Step 1: Write the failing launcher tests**

Assert every production launcher sources the shared lifecycle helper, exports one gateway URL plus a stable caller ID to all REST consumers, rejects a protocol mismatch, and distinguishes `cooling_down` from ready. Assert no launcher contains a direct Futures REST escape hatch.

**Step 2: Run tests and verify RED**

Run: `bash scripts/tests/test_start_binance_rest_gateway.sh`

Run: `cargo test --test start_services_script -- --nocapture`

Expected: FAIL because only the Path Structure launcher currently injects the gateway URL.

**Step 3: Implement the shared launcher helper**

Move discovery, ownership, protocol validation, cooldown reporting, and cleanup into one sourced library. Start/reuse the gateway once at the top-level owner and propagate its address to every child. During an active cooldown, print the exact recovery time and exit without starting consumers or polling Binance.

**Step 4: Run launcher tests and verify GREEN**

Run the same two commands from Step 2.

Expected: PASS.

**Step 5: Commit**

```bash
git add scripts/lib/binance_rest_gateway.sh scripts/start_binance_rest_gateway.sh scripts/start_ten_minute_path_structure_live.sh scripts/start_clean_research.sh scripts/start_research_supervised.sh scripts/start_all_strategy_research.sh scripts/start_all_research.sh scripts/tests/test_start_binance_rest_gateway.sh tests/start_services_script.rs
git commit -m "fix(runtime): enforce one Binance REST egress"
```

### Task 6: Prove WebSocket-first behavior and bounded REST recovery

**Files:**
- Modify: `crates/trading-runtime/src/liquidity/engine/tests.rs`
- Modify: `crates/trading-runtime/src/liquidity_driver.rs`
- Test: `crates/trading-infra/tests/binance_rest_gateway_service.rs`

**Step 1: Write the failing tests**

Test that healthy depth and aggregate-trade WebSocket sequences cause no periodic REST polling, depth REST is requested only for bootstrap or a detected sequence gap, aggTrade REST is requested only for a detected trade gap, and repeated failure respects one shared backoff.

**Step 2: Run tests and verify RED**

Run: `cargo test -p trading-runtime liquidity -- --nocapture`

Expected: any unbounded or periodic fallback behavior fails the new assertions.

**Step 3: Make the smallest runtime corrections**

Remove periodic REST behavior found by the tests, preserve existing freshness and execution-grade gates, and keep recovery serialized through the gateway.

**Step 4: Run focused tests and verify GREEN**

Run: `cargo test -p trading-runtime liquidity -- --nocapture`

Expected: PASS.

**Step 5: Commit**

```bash
git add crates/trading-runtime/src/liquidity/engine/tests.rs crates/trading-runtime/src/liquidity_driver.rs crates/trading-infra/tests/binance_rest_gateway_service.rs
git commit -m "fix(runtime): keep market collection websocket first"
```

### Task 7: Full verification without deployment

**Files:**
- Verify only; do not modify datasets or runtime logs.

**Step 1: Format and inspect changes**

Run: `cargo fmt --all -- --check`

Run: `git diff --check`

Expected: PASS.

**Step 2: Run affected workspace tests**

Run: `cargo test -p trading-infra`

Run: `cargo test -p trading-runtime`

Run: `cargo test --test start_services_script --test ten_minute_path_structure_raw_v2_cli -- --nocapture`

Run: `bash scripts/tests/test_start_binance_rest_gateway.sh`

Expected: PASS.

**Step 3: Build release binaries**

Run: `cargo build --release --bin binance_rest_gateway --bin trading_system --bin trading_research --features research-cli`

Expected: PASS.

**Step 4: Perform a local fake-upstream smoke test**

Start the gateway against a local controlled HTTP fixture, launch two consumers, and verify one upstream request, caller attribution, persisted cooldown after restart, and zero upstream calls during cooldown. Do not contact Binance and do not deploy.

**Step 5: Review scope**

Confirm the final diff excludes logs, datasets, model artifacts, unrelated user changes, deployment files, and model/probability behavior.
