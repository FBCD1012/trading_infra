# Binance REST Gateway Implementation Plan

> **For Claude:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task.

**Goal:** Centralize Binance Futures REST traffic behind one local gateway while preserving WebSocket-first realtime facts and making rate-limit recovery safe for Path Structure.

**Architecture:** Keep existing WebSocket producers as the high-frequency source. Add a gateway-backed `BinanceRestClient` with a shared scheduler for all Futures REST requests in the runtime process, then expose the same policy through a local HTTP gateway for separate research processes. The gateway owns quotas, short-lived cache, request coalescing, priority, Retry-After cooldown, and pending recovery state.

**Tech Stack:** Rust workspace, Tokio, Axum, reqwest, serde, existing `trading-core`/`trading-infra`/`trading-runtime` contracts and shell launchers.

---

### Task 1: Restore the baseline source-quality invariant

**Files:**
- Modify: `crates/trading-infra/src/path_structure_sources.rs`
- Test: `crates/trading-infra/tests/path_structure_sources.rs`

**Step 1: Write the failing test**

Keep the existing `rejects_stale_or_non_execution_grade_source` assertion as the focused regression test.

**Step 2: Run it to verify it fails**

Run: `cargo test -p trading-infra --test path_structure_sources rejects_stale_or_non_execution_grade_source`
Expected: FAIL because `fetch_fresh` accepts `execution_grade=false`.

**Step 3: Implement the minimal fix**

Add a fail-closed `ensure!(response.snapshot.is_execution_grade, ...)` check immediately after protocol validation and before returning facts.

**Step 4: Run the test to verify it passes**

Run the focused test, then `cargo test -p trading-infra --test path_structure_sources`.

**Step 5: Commit**

`git add crates/trading-infra/src/path_structure_sources.rs crates/trading-infra/tests/path_structure_sources.rs && git commit -m 'fix(path): reject non execution-grade source'`

### Task 2: Specify gateway request identity and rate-limit policy

**Files:**
- Create: `crates/trading-infra/src/binance_rest_gateway.rs`
- Modify: `crates/trading-infra/src/lib.rs`
- Test: `crates/trading-infra/tests/binance_rest_gateway.rs`

**Step 1: Write failing tests**

Test canonical request keys for endpoint/path/query, weighted token consumption, same-key coalescing, and priority ordering where AggTrade recovery precedes OI/Kline.

**Step 2: Verify RED**

Run: `cargo test -p trading-infra --test binance_rest_gateway`
Expected: FAIL because the gateway policy types do not exist.

**Step 3: Implement minimal pure policy**

Add typed `RestRequestClass`, `RestRequestKey`, `RateLimitState`, `CooldownReason`, and a deterministic scheduler/decision function. Do not perform I/O in this module. Make cooldown monotonic and never shorten an existing 429/418 deadline.

**Step 4: Verify GREEN**

Run the focused integration test and `cargo test -p trading-infra --lib`.

**Step 5: Commit**

`git add crates/trading-infra/src/binance_rest_gateway.rs crates/trading-infra/src/lib.rs crates/trading-infra/tests/binance_rest_gateway.rs && git commit -m 'feat(infra): add Binance REST gateway policy'`

### Task 3: Put shared state behind the Futures REST client

**Files:**
- Modify: `crates/trading-infra/src/binance_rest.rs`
- Modify: `crates/trading-infra/src/binance_rest_gateway.rs`
- Test: `crates/trading-infra/src/binance_rest.rs`

**Step 1: Write failing tests**

Use a local HTTP test server to assert identical concurrent OI/Kline requests produce one upstream request, cached responses honor TTL, and a simulated 429/418 prevents subsequent low-priority requests until cooldown expires.

**Step 2: Verify RED**

Run: `cargo test -p trading-infra binance_rest::tests::shared_gateway`
Expected: FAIL because existing clients send every request directly.

**Step 3: Implement minimal adapter**

Give `BinanceRestClient` an `Arc` shared gateway state for clones in one process. Route Futures REST methods through it while preserving existing public methods and return types. Parse `Retry-After` on both 429 and 418, classify rate-limit failures, and expose no retry loop that can bypass the shared state.

**Step 4: Verify GREEN**

Run focused tests, then all `trading-infra` tests.

**Step 5: Commit**

`git add crates/trading-infra/src/binance_rest.rs crates/trading-infra/src/binance_rest_gateway.rs && git commit -m 'feat(infra): share Binance Futures REST state'`

### Task 4: Add the local gateway service

**Files:**
- Create: `crates/trading-infra/src/binance_rest_gateway_service.rs`
- Modify: `crates/trading-infra/src/lib.rs`
- Modify: `Cargo.toml` or the relevant crate manifest for the binary target
- Create: `crates/trading-infra/src/bin/binance_rest_gateway.rs`
- Test: `crates/trading-infra/tests/binance_rest_gateway_service.rs`

**Step 1: Write failing tests**

Test authenticated-free local endpoints for health/status, proxy request validation, response passthrough, cache hit, queue priority, and 418 global cooldown visible to all local clients.

**Step 2: Verify RED**

Run: `cargo test -p trading-infra --test binance_rest_gateway_service`
Expected: FAIL because the service and routes are absent.

**Step 3: Implement service**

Build an Axum service bound to `127.0.0.1` only. Accept a versioned internal request contract, enqueue typed requests, and proxy to Binance through one gateway-owned reqwest client. Return explicit unavailable/cooldown responses rather than empty successful payloads. Keep credentials and Binance base URLs in process configuration, not request input.

**Step 4: Verify GREEN**

Run service tests and `cargo test -p trading-infra`.

**Step 5: Commit**

`git add crates/trading-infra/src/binance_rest_gateway_service.rs crates/trading-infra/src/bin crates/trading-infra/src/lib.rs Cargo.toml && git commit -m 'feat(infra): add local Binance REST gateway service'`

### Task 5: Route runtime callers and remove independent retry loops

**Files:**
- Modify: `crates/trading-runtime/src/liquidity_driver.rs`
- Modify: `crates/trading-runtime/src/open_interest.rs`
- Modify: `crates/trading-runtime/src/liquidity/engine/bootstrap.rs`
- Modify: `crates/trading-runtime/src/app/seed_recovery.rs`
- Tests: `crates/trading-runtime/src/liquidity/engine/tests.rs`, `crates/trading-runtime/src/config/tests.rs`

**Step 1: Write failing tests**

Assert that AggTrade recovery, depth resync, OI refresh, and ticker fallback submit their request class to the shared gateway; assert independent retry loops cannot issue requests during global cooldown.

**Step 2: Verify RED**

Run focused runtime tests and inspect expected missing gateway instrumentation.

**Step 3: Implement routing**

Pass one shared gateway-backed client through bootstrap and driver clones. Preserve WebSocket event handlers as the high-frequency path. Make OI/Kline refresh use cache and configured minimum intervals. Remove duplicate retry sleeps at callers, leaving retry scheduling to the gateway.

**Step 4: Verify GREEN**

Run runtime focused tests, then `cargo test -p trading-runtime`.

**Step 5: Commit**

`git add crates/trading-runtime && git commit -m 'refactor(runtime): route Futures REST through gateway'`

### Task 6: Make Path recovery durable and causally explicit

**Files:**
- Modify: `crates/trading-research/src/ten_minute_path_structure_raw_v2/mod.rs`
- Modify: `crates/trading-research/src/bin/ten_minute_path_structure_raw_oos.rs`
- Modify: `crates/trading-core/src/path_structure_raw_v2.rs`
- Tests: `crates/trading-core/tests/path_structure_raw_v2.rs`, `tests/ten_minute_path_structure_raw_v2_recorder.rs`

**Step 1: Write failing tests**

Test that a REST cooldown during an active window leaves settlement pending, that recovered points are accepted before a bounded recovery deadline, and that deadline expiry creates a durable unavailable reason with recovery metadata.

**Step 2: Verify RED**

Run the focused core/research tests; expected failure is absent pending state/metadata.

**Step 3: Implement minimal state extension**

Add versioned pending-recovery state without changing existing trainable labels. Persist last missing second, next recovery attempt, deadline, and source error class. Never fabricate prices or fill a Binance sequence gap from another exchange.

**Step 4: Verify GREEN**

Run focused tests and all affected research tests.

**Step 5: Commit**

`git add crates/trading-core/src/path_structure_raw_v2.rs crates/trading-core/tests/path_structure_raw_v2.rs crates/trading-research/src/ten_minute_path_structure_raw_v2 crates/trading-research/src/bin/ten_minute_path_structure_raw_oos.rs tests/ten_minute_path_structure_raw_v2_recorder.rs && git commit -m 'fix(path): persist bounded recovery state'`

### Task 7: Add operator launcher, status, and failure cleanup

**Files:**
- Create: `scripts/start_binance_rest_gateway.sh`
- Modify: `scripts/start_ten_minute_path_structure_live.sh`
- Create: `scripts/tests/test_start_binance_rest_gateway.sh`
- Modify: `tests/start_services_script.rs`

**Step 1: Write failing launcher tests**

Test localhost-only bind, readiness before dependent startup, reuse of a healthy gateway, owned-child cleanup on SIGINT, and refusal to start consumers when gateway health is unavailable.

**Step 2: Verify RED**

Run: `bash scripts/tests/test_start_binance_rest_gateway.sh`
Expected: FAIL because the launcher is absent.

**Step 3: Implement launcher**

Start/reuse gateway before Liquidity and Path, pass gateway URL through environment, record ownership, and use bounded cleanup. Keep a separate component launcher for debugging, clearly requiring a prestarted gateway.

**Step 4: Verify GREEN**

Run shell tests, `bash -n` on changed scripts, and the existing startup script tests.

**Step 5: Commit**

`git add scripts tests/start_services_script.rs && git commit -m 'feat(runtime): launch shared Binance REST gateway'`

### Task 8: End-to-end verification and release evidence

**Files:**
- Modify: `docs/plans/2026-09-10-binance-rest-gateway-design.md` only if evidence links need updating
- Create: `docs/reports/2026-09-10-binance-rest-gateway-verification.md`

**Step 1: Run focused tests**

Run all gateway, Binance REST, Path recovery, runtime, and launcher tests.

**Step 2: Run workspace checks**

Run `cargo fmt --all -- --check`, affected crate tests, `cargo test --workspace`, and `bash -n` for every changed shell script.

**Step 3: Exercise a local proxy scenario**

Use a deterministic local upstream that emits 429/418 and verify one cooldown is observed by multiple clients, WebSocket paths remain independent, and no low-priority request leaks through.

**Step 4: Record evidence**

Document test counts, cooldown behavior, cache/coalescing counts, startup/cleanup behavior, and known limits. Keep research-only status until live Future OOS confirms Path recovery improvement.

**Step 5: Commit**

`git add docs/reports/2026-09-10-binance-rest-gateway-verification.md && git commit -m 'docs: record Binance REST gateway verification'`
