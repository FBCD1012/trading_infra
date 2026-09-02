# BTC Options Market Research V1 Implementation Plan

> **For Claude:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task.

**Goal:** Build an isolated, BTC-only Binance Options collector and deterministic market-portrait CLI without training or changing any trading model.

**Architecture:** Binance Options REST/WebSocket transport and wire decoding live in `trading-infra`; normalized option facts, deterministic analysis, recorder lifecycle, and CLI live in `trading-research`. A single-purpose launcher starts only this research collector and owns readiness, locking, shutdown, and diagnostics.

**Tech Stack:** Rust 2024, Tokio, reqwest/rustls, tokio-tungstenite, Serde, CSV/Gzip, Clap, existing trading-infra atomic storage/process-lock utilities.

---

### Task 1: Define normalized BTC option facts

**Files:**
- Create: `crates/trading-research/src/btc_options/mod.rs`
- Create: `crates/trading-research/src/btc_options/contracts.rs`
- Modify: `crates/trading-research/src/lib.rs`
- Test: `crates/trading-research/tests/btc_options_contracts.rs`

**Step 1: Write the failing test**

Add contract tests constructing a BTC call and put and asserting:

```rust
assert_eq!(call.underlying, "BTCUSDT");
assert_eq!(call.option_type, OptionTypeV1::Call);
assert!(call.validate().is_ok());
assert!(non_btc.validate().is_err());
```

Also assert JSON round-trip preserves absent Greeks as `None`, not `0.0`.

**Step 2: Run test to verify it fails**

Run: `cargo test -p trading-research --test btc_options_contracts`

Expected: FAIL because `btc_options` and its V1 contracts do not exist.

**Step 3: Write minimal implementation**

Define versioned contracts:

```rust
pub enum OptionTypeV1 { Call, Put }
pub enum OptionDataStatusV1 { Warming, Available, Partial, Unavailable }
pub struct BtcOptionContractV1 { /* identity, expiry, strike, type, status */ }
pub struct BtcOptionQuoteV1 { /* clocks, bid/ask, IV, Greeks, OI, volume */ }
```

Validation must require BTC underlying, positive strike, future/nonzero expiry, finite positive prices where present, and finite optional analytics. Do not require optional fields to exist.

**Step 4: Run test to verify it passes**

Run: `cargo test -p trading-research --test btc_options_contracts`

Expected: PASS.

**Step 5: Commit**

```bash
git add crates/trading-research/src/lib.rs crates/trading-research/src/btc_options crates/trading-research/tests/btc_options_contracts.rs
git commit -m "feat: define BTC options research facts"
```

### Task 2: Add Binance Options REST transport

**Files:**
- Create: `crates/trading-infra/src/binance_options_rest.rs`
- Modify: `crates/trading-infra/src/lib.rs`
- Test: `crates/trading-infra/tests/binance_options_rest.rs`

**Step 1: Write the failing test**

Use representative official `exchangeInfo`, ticker/mark, and open-interest payload fixtures. Assert that parsing preserves:

```rust
assert_eq!(contract.symbol, "BTC-260925-80000-C");
assert_eq!(contract.expiry_ms, expected_expiry_ms);
assert_eq!(quote.mark_iv, Some(0.462));
assert_eq!(quote.delta, None); // missing remains missing
```

Test BTC-only filtering and rejection of malformed numeric fields.

**Step 2: Run test to verify it fails**

Run: `cargo test -p trading-infra --test binance_options_rest`

Expected: FAIL because the transport/parser is absent.

**Step 3: Write minimal implementation**

Add `BinanceOptionsRestClient` using the existing proxy/client conventions. Support public `/eapi/v1/exchangeInfo` and the minimum public market endpoints needed for catalogue, mark/Greeks, and open interest. Make base URL injectable for fixture-server tests and configurable through `BINANCE_OPTIONS_REST`.

Keep exchange wire structs private and return infra DTOs; do not import research types into infra.

**Step 4: Run test to verify it passes**

Run: `cargo test -p trading-infra --test binance_options_rest`

Expected: PASS.

**Step 5: Commit**

```bash
git add crates/trading-infra/src/lib.rs crates/trading-infra/src/binance_options_rest.rs crates/trading-infra/tests/binance_options_rest.rs
git commit -m "feat: add Binance options REST transport"
```

### Task 3: Add Binance Options stream decoding and reconnect boundary

**Files:**
- Create: `crates/trading-infra/src/binance_options_ws.rs`
- Modify: `crates/trading-infra/src/lib.rs`
- Test: `crates/trading-infra/tests/binance_options_ws.rs`

**Step 1: Write the failing test**

Add fixtures for option ticker/book/depth/trade stream messages. Assert event/transaction time, symbol, bid/ask, IV and Greeks are decoded without losing optionality. Assert ping/close/idle produces an explicit reconnect outcome.

**Step 2: Run test to verify it fails**

Run: `cargo test -p trading-infra --test binance_options_ws`

Expected: FAIL because the stream module is absent.

**Step 3: Write minimal implementation**

Use `websocket_transport::connect_binance_websocket`, an Options-specific base URL, bounded idle timeout, and typed public events. Keep subscription construction deterministic and enforce BTC symbols before events leave the transport module.

**Step 4: Run test to verify it passes**

Run: `cargo test -p trading-infra --test binance_options_ws`

Expected: PASS.

**Step 5: Commit**

```bash
git add crates/trading-infra/src/lib.rs crates/trading-infra/src/binance_options_ws.rs crates/trading-infra/tests/binance_options_ws.rs
git commit -m "feat: stream Binance BTC options market data"
```

### Task 4: Implement deterministic option-chain analysis

**Files:**
- Create: `crates/trading-research/src/btc_options/analysis.rs`
- Test: `crates/trading-research/tests/btc_options_analysis.rs`

**Step 1: Write the failing tests**

Create small synthetic chains and separately test:

- nearest-expiry and ATM selection;
- term structure ordered by expiry;
- closest available 25-delta call and put plus achieved delta error;
- put/call OI and volume ratios;
- gamma concentration strike/range;
- rejection of stale, crossed, missing, and non-finite quotes;
- deterministic result independent of input row order.

Example assertion:

```rust
assert_eq!(portrait.atm_strike, Some(80_000.0));
assert_eq!(portrait.skew_25d_vol_points, Some(3.1));
assert_eq!(portrait.usable_contracts, 4);
```

**Step 2: Run tests to verify they fail**

Run: `cargo test -p trading-research --test btc_options_analysis`

Expected: FAIL because analysis functions are absent.

**Step 3: Write minimal implementation**

Implement pure functions over normalized facts. All aggregates expose numerator/denominator counts and return `None` when coverage is insufficient. Do not infer directional labels or trading advice.

**Step 4: Run tests to verify they pass**

Run: `cargo test -p trading-research --test btc_options_analysis`

Expected: PASS.

**Step 5: Commit**

```bash
git add crates/trading-research/src/btc_options/analysis.rs crates/trading-research/tests/btc_options_analysis.rs
git commit -m "feat: derive BTC options market portraits"
```

### Task 5: Add dedicated persistence and recovery

**Files:**
- Create: `crates/trading-research/src/btc_options/persistence.rs`
- Test: `crates/trading-research/tests/btc_options_persistence.rs`

**Step 1: Write the failing tests**

Test atomic catalogue/state replacement, append-only portrait rows, hourly raw-quote partition naming, missing-value CSV encoding, restart recovery, and low-disk pause that leaves the process alive.

**Step 2: Run tests to verify they fail**

Run: `cargo test -p trading-research --test btc_options_persistence`

Expected: FAIL because the recorder is absent.

**Step 3: Write minimal implementation**

Compose existing `trading-infra::storage` helpers. Persist under an injected output root; include schema version, run ID, configuration hash, exchange time, and local receipt time. Never delete old option data automatically.

**Step 4: Run tests to verify they pass**

Run: `cargo test -p trading-research --test btc_options_persistence`

Expected: PASS.

**Step 5: Commit**

```bash
git add crates/trading-research/src/btc_options/persistence.rs crates/trading-research/tests/btc_options_persistence.rs
git commit -m "feat: persist BTC options research data"
```

### Task 6: Build the collector CLI and concise renderer

**Files:**
- Create: `crates/trading-research/src/bin/btc_options_research.rs`
- Create: `crates/trading-research/src/btc_options/collector.rs`
- Create: `crates/trading-research/src/btc_options/display.rs`
- Test: `crates/trading-research/tests/btc_options_collector.rs`

**Step 1: Write the failing tests**

Test catalogue-before-stream startup, refresh scheduling, quote merge by contract identity, stale transition, bounded reconnect, minute portrait emission, and stable Chinese CLI lines. Verify the rendered text contains `RESEARCH ONLY · NO TRADE` and never contains `BUY`, `SELL`, `做多`, or `做空`.

**Step 2: Run tests to verify they fail**

Run: `cargo test -p trading-research --test btc_options_collector`

Expected: FAIL because the collector and binary are absent.

**Step 3: Write minimal implementation**

Implement a collector state machine with explicit catalogue, connectivity, freshness, coverage, and persistence states. Accept endpoint/output/freshness/interval/proxy options through Clap. Render in place for normal updates and print durable transition/error lines.

**Step 4: Run tests to verify they pass**

Run:

```bash
cargo test -p trading-research --test btc_options_collector
cargo check -p trading-research --bin btc_options_research
```

Expected: PASS.

**Step 5: Commit**

```bash
git add crates/trading-research/src/btc_options crates/trading-research/src/bin/btc_options_research.rs crates/trading-research/tests/btc_options_collector.rs
git commit -m "feat: run BTC options research collector"
```

### Task 7: Add isolated operator launcher

**Files:**
- Create: `scripts/start_btc_options_research.sh`
- Create: `scripts/tests/test_start_btc_options_research.sh`
- Modify: `config.yaml`

**Step 1: Write the failing launcher test**

Assert the launcher:

- starts/builds only `btc_options_research`;
- does not mention or start liquidity, Path Risk, M2/M3, joint probability, Alpha, settlement, or trading runtime;
- detects and recovers a stale owned lock but refuses a live duplicate;
- forwards proxy/output/freshness settings;
- reaps the owned process on `Ctrl-C`;
- surfaces startup logs and exits instead of empty polling.

**Step 2: Run test to verify it fails**

Run: `bash scripts/tests/test_start_btc_options_research.sh`

Expected: FAIL because the launcher is absent.

**Step 3: Write minimal implementation**

Add a thin launcher using `scripts/lib/process_tree.sh`. Add a disabled-by-default `btc_options_research` config section with BTC fixed as the supported underlying. The launcher must have a usable default invocation:

```bash
bash scripts/start_btc_options_research.sh
```

**Step 4: Run test to verify it passes**

Run: `bash scripts/tests/test_start_btc_options_research.sh`

Expected: PASS.

**Step 5: Commit**

```bash
git add config.yaml scripts/start_btc_options_research.sh scripts/tests/test_start_btc_options_research.sh
git commit -m "feat: launch isolated BTC options research"
```

### Task 8: Full verification and operator documentation

**Files:**
- Modify: `README.md`
- Create: `docs/research/btc-options-market-research-v1.md`

**Step 1: Document exact behavior**

Document the one-command launcher, output fields, storage paths, freshness semantics, proxy variables, disk protection, and the explicit no-model/no-trade boundary.

**Step 2: Run focused verification**

Run:

```bash
cargo test -p trading-infra --test binance_options_rest --test binance_options_ws
cargo test -p trading-research --test btc_options_contracts --test btc_options_analysis --test btc_options_persistence --test btc_options_collector
bash scripts/tests/test_start_btc_options_research.sh
```

Expected: all PASS.

**Step 3: Run workspace verification**

Run:

```bash
cargo fmt --check
cargo check --workspace --all-targets
cargo test --workspace --all-targets
cargo build --release -p trading-research --bin btc_options_research
```

Expected: all PASS. If a pre-existing long-running test prevents completion, record the exact test and verify all affected targets independently; do not describe an interrupted run as passing.

**Step 4: Perform a bounded public-data smoke run**

Run the launcher in research-only mode long enough to obtain a catalogue and one complete portrait. Confirm BTC-only symbols, nonnegative age, explicit coverage, no unrelated processes, and clean Ctrl-C shutdown. Do not place or sign any order.

**Step 5: Commit**

```bash
git add README.md docs/research/btc-options-market-research-v1.md
git commit -m "docs: explain BTC options research workflow"
```
