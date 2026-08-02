# Crowd Entry Order-Flow Monte Carlo Implementation Plan

> **For Claude:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task.

**Goal:** Build an isolated Rust order-flow Monte Carlo probability layer for Crowd Entry that freezes one reproducible UP/DOWN simulation per fixed ten-minute contract and validates it against the correct window-open strike.

**Architecture:** Add pure empirical-input and deterministic-simulation modules under `src/crowd_entry`, then attach one frozen simulation result to the existing contract-owned state engine. Introduce v3 contract persistence/settlement schemas so corrected strike semantics never mix with v2 data, while the standalone command continues to reuse the liquidity service read-only and remains Research-only.

**Tech Stack:** Rust 2024, existing Tokio runtime, Serde/JSON, existing CSV and SQLite settlement infrastructure, custom deterministic SplitMix64 sampler with no new network or execution dependency.

---

### Task 1: Add Monte Carlo configuration and versioned data structures

**Files:**
- Modify: `src/config/crowd_entry.rs`
- Modify: `config.yaml`
- Create: `src/crowd_entry/monte_carlo.rs`
- Modify: `src/crowd_entry/mod.rs`
- Test: `src/config/tests.rs`
- Test: `src/crowd_entry/monte_carlo.rs`

**Step 1: Write the failing configuration tests**

Assert safe, Research-only defaults:

```rust
let config = Config::default().crowd_entry_forecast;
assert_eq!(config.monte_carlo_paths, 20_000);
assert_eq!(config.monte_carlo_batches, 20);
assert_eq!(config.monte_carlo_step_secs, 5);
assert_eq!(config.monte_carlo_min_recent_trades, 20);
assert!((config.monte_carlo_advice_threshold - 0.57).abs() < 1e-12);
```

Add deserialization coverage for the same keys in `config.yaml`.

**Step 2: Run the test and verify it fails**

Run: `cargo test config::tests::crowd_entry --lib`

Expected: FAIL because the Monte Carlo fields do not exist.

**Step 3: Add the minimal configuration and types**

Add bounded configuration fields and validation. Define these versioned structures in `monte_carlo.rs`:

```rust
pub const MONTE_CARLO_VERSION: &str = "crowd_entry_order_flow_mc.v1";

pub enum MonteCarloReadiness { Ready, NotReady }
pub enum SimulatedCrowdSide { Long, Short, Inactive }

pub struct MonteCarloEstimateV1 {
    pub version: String,
    pub seed: u64,
    pub path_count: usize,
    pub valid_path_count: usize,
    pub readiness: MonteCarloReadiness,
    pub blockers: Vec<String>,
    pub window_open_price: f64,
    pub signal_price: f64,
    pub p_crowd_long: Option<f64>,
    pub p_crowd_short: Option<f64>,
    pub p_inactive: Option<f64>,
    pub p_up: Option<f64>,
    pub p_down: Option<f64>,
    pub p_up_ci_low: Option<f64>,
    pub p_up_ci_high: Option<f64>,
    pub p_follow_given_long: Option<f64>,
    pub p_fade_given_long: Option<f64>,
    pub p_follow_given_short: Option<f64>,
    pub p_fade_given_short: Option<f64>,
    pub parameter_snapshot: MonteCarloParameterSnapshotV1,
}
```

Probabilities are `Option<f64>` so missing inputs cannot silently become `50/50`.

**Step 4: Add invariant tests**

Test that READY estimates require finite positive strike/signal prices, positive path counts, complementary UP/DOWN probabilities, and crowd probabilities summing to one. Test that NOT_READY estimates contain blockers and no headline probability.

**Step 5: Run tests and commit**

Run: `cargo test crowd_entry::monte_carlo config::tests --lib`

Expected: PASS.

Commit: `feat: add crowd entry monte carlo data contract`

### Task 2: Extract empirical simulation inputs from the existing liquidity snapshot

**Files:**
- Create: `src/crowd_entry/monte_carlo_input.rs`
- Modify: `src/crowd_entry/mod.rs`
- Modify: `src/crowd_entry/runtime.rs`
- Test: `src/crowd_entry/monte_carlo_input.rs`

**Step 1: Write failing extraction tests**

Build snapshot fixtures and assert extraction of:

- ten-minute `window_open_price` from `liquidity_map.window_open`;
- current/signal price and remaining milliseconds;
- timestamped aggressive trade marks;
- empirical adjacent log-return residuals;
- buy/sell quantities and arrival counts over 10 and 60 seconds;
- visible bid/ask quantities from `orderbook_summary`;
- nearest depth-band notional and withdrawal changes;
- fresh OI change without using OI as a standalone direction;
- explicit blockers for invalid strike, insufficient trades, zero usable depth, or insufficient return history.

**Step 2: Run the focused tests and verify failure**

Run: `cargo test crowd_entry::monte_carlo_input --lib`

Expected: FAIL because the input extractor does not exist.

**Step 3: Implement the pure extractor**

Define `MonteCarloInputV1` and `extract_monte_carlo_input(snapshot, candidate, oi, config)`. Sort/deduplicate aggregate trades by `(timestamp, aggregate_trade_id)`, reject future trades, and clamp history to the available recent window. Do not start a new feed or REST client.

Use quantity-based depth when available. If only notional depth is available, convert it using the current price and record the source in the parameter snapshot.

**Step 4: Run tests and commit**

Run: `cargo test crowd_entry::monte_carlo_input --lib`

Expected: PASS.

Commit: `feat: extract crowd entry simulation inputs`

### Task 3: Implement the deterministic order-flow Monte Carlo engine

**Files:**
- Modify: `src/crowd_entry/monte_carlo.rs`
- Test: `src/crowd_entry/monte_carlo.rs`

**Step 1: Write failing deterministic-engine tests**

Add fixtures covering:

1. identical contract ID and inputs produce identical output;
2. changing the contract ID changes the seed;
3. stronger aggressive buys increase `p_crowd_long` relative to a mirrored fixture;
4. lower ask depth increases bullish impact for the same buy flow;
5. high flow with weak price displacement increases absorption and lowers follow probability;
6. stale/missing OI is neutral rather than bearish;
7. strong fresh OI expansion increases persistence only in the already selected flow direction;
8. all probabilities remain finite and in `[0, 1]`;
9. insufficient history returns NOT_READY with no fabricated `0.5`;
10. each test uses a small path count while production defaults remain 20,000.

**Step 2: Run tests and verify failure**

Run: `cargo test crowd_entry::monte_carlo::tests --lib`

Expected: FAIL because simulation is not implemented.

**Step 3: Implement deterministic sampling primitives**

Implement a private SplitMix64 generator:

```rust
struct DeterministicRng { state: u64 }
fn next_u64(&mut self) -> u64;
fn uniform(&mut self) -> f64;
fn index(&mut self, len: usize) -> usize;
```

Derive the seed from the stable contract ID plus `MONTE_CARLO_VERSION` with a stable in-project hash. Do not use randomized `HashMap` hashing.

**Step 4: Implement parameter estimation**

Estimate and bound:

```text
buy_rate_60s, sell_rate_60s
buy_burst  = clamp(buy_qty_10s / (buy_qty_60s / 6), 0.25, 4)
sell_burst = clamp(sell_qty_10s / (sell_qty_60s / 6), 0.25, 4)
impact_elasticity = bounded observed_price_response / bounded signed_flow_pressure
absorption = high when abs(CVD) is large and abs(price_change) is small
resilience = function of bid/ask replenishment and withdrawal
oi_persistence = neutral at 1.0 unless fresh aligned expansion exists
```

All bounds and sources are persisted in `MonteCarloParameterSnapshotV1`.

**Step 5: Simulate future order flow before price**

For each five-second step until the fixed target:

- sample clustered buy/sell arrival counts from bounded rates;
- sample marked trade quantities from recent same-side empirical trades;
- compute signed pressure against current usable depth;
- apply impact elasticity, absorption, and resilience;
- sample a short block of empirical residual returns;
- evolve log price and cumulative simulated CVD;
- classify crowd activation and direction using a persisted minimum-volume threshold.

Classify terminal UP/DOWN against `window_open_price`, not signal price.

**Step 6: Calculate batch uncertainty and conditional probabilities**

Split paths into deterministic batches. Use the 2.5th and 97.5th percentiles of batch UP rates as the displayed simulation interval. Count FOLLOW/FADE only within activated LONG/SHORT paths; use `None` when no valid conditional denominator exists.

**Step 7: Run focused tests and commit**

Run: `cargo test crowd_entry::monte_carlo --lib`

Expected: PASS.

Commit: `feat: simulate crowd order flow and ten minute outcomes`

### Task 4: Freeze one Monte Carlo result in the contract state engine

**Files:**
- Modify: `src/crowd_entry/contract.rs`
- Modify: `src/crowd_entry/runtime.rs`
- Test: `src/crowd_entry/contract.rs`
- Test: `src/crowd_entry/runtime.rs`

**Step 1: Write failing lifecycle tests**

Assert that:

- deterministic primary-zone selection occurs before input extraction;
- the first eligible snapshot attaches one estimate to one contract;
- same-side resonance does not rerun simulation;
- later opposite evidence does not replace the frozen estimate or seed;
- a new ten-minute window receives a new estimate;
- NOT_READY is frozen as NOT_READY rather than recalculated repeatedly.

**Step 2: Run tests and verify failure**

Run: `cargo test crowd_entry::contract crowd_entry::runtime --lib`

Expected: FAIL because `RegisteredContract` has no frozen Monte Carlo value.

**Step 3: Add the narrow state-engine boundary**

Expose deterministic primary selection on `ContractCandidateBatch`. Runtime extracts inputs and runs the simulator once for that primary, then passes the immutable estimate into contract registration. Store it on `RegisteredContract` and clone it into the durable settlement payload.

Keep the old v2 structs readable, but stop using the old linear structural probability as the new contract recommendation source.

**Step 4: Run tests and commit**

Run: `cargo test crowd_entry::contract crowd_entry::runtime --lib`

Expected: PASS.

Commit: `feat: freeze monte carlo result per crowd contract`

### Task 5: Add v3 recorders and isolated output paths

**Files:**
- Create: `src/crowd_entry/monte_carlo_recorder.rs`
- Modify: `src/crowd_entry/mod.rs`
- Modify: `src/crowd_entry/recorder.rs`
- Modify: `src/crowd_entry/runtime.rs`
- Test: `src/crowd_entry/monte_carlo_recorder.rs`
- Test: `src/crowd_entry/recorder.rs`
- Test: `tests/crowd_entry_forecast_process.rs`

**Step 1: Write failing recorder/layout tests**

Require these new paths:

```text
monte_carlo_probabilities_v1.csv
monte_carlo_settlements_v1.csv
settlement_control_v3.sqlite3
```

Assert one probability row per contract, append idempotency across restart, JSON persistence of the full parameter snapshot, rotation on incompatible headers, and rejection of overlap with configured infrastructure paths.

**Step 2: Run tests and verify failure**

Run: `cargo test crowd_entry::monte_carlo_recorder crowd_entry::recorder --lib`

Expected: FAIL because the paths and recorder do not exist.

**Step 3: Implement recorder and layout**

Use the existing CSV writer/header policy and ID loader. Do not modify or append to `advice_v2.csv`, `settlements_v2.csv`, or `advice_settlements_v2.csv` with new semantics.

**Step 4: Run tests and commit**

Run: `cargo test crowd_entry::monte_carlo_recorder crowd_entry::recorder --lib`

Expected: PASS.

Commit: `feat: persist isolated crowd monte carlo forecasts`

### Task 6: Correct fixed-window settlement and probability diagnostics

**Files:**
- Modify: `src/crowd_entry/settlement.rs`
- Modify: `src/crowd_entry/runtime.rs`
- Test: `src/crowd_entry/settlement.rs`

**Step 1: Write failing settlement tests**

Use a contract with:

```text
window_open_price = 100
signal_price      = 102
settlement_price  = 101
```

Assert the corrected result is UP because `101 > 100`, proving it does not use the signal price. Also test DOWN, FLAT, late invalidation, Brier error `(p_up - outcome)^2`, idempotent restart delivery, and preservation of the frozen seed/parameters.

**Step 2: Run tests and verify failure**

Run: `cargo test crowd_entry::settlement --lib`

Expected: FAIL because v2 settlement compares against signal entry price.

**Step 3: Add a v3 settlement payload/result and adapter**

Register a new Crowd Entry settlement payload version containing `window_open_price`, `signal_price`, and `MonteCarloEstimateV1`. Resolve the event outcome against `window_open_price`, while retaining signal price only for manual-entry path markouts.

Write only `monte_carlo_settlements_v1.csv` for the new probability diagnostics. Keep legacy payload deserialization and v2 delivery intact.

**Step 4: Run tests and commit**

Run: `cargo test crowd_entry::settlement --lib`

Expected: PASS.

Commit: `fix: settle crowd contracts against window open`

### Task 7: Replace the terminal heuristic with the Monte Carlo evidence block

**Files:**
- Modify: `src/crowd_entry/display.rs`
- Modify: `src/crowd_entry/runtime.rs`
- Test: `src/crowd_entry/display.rs`

**Step 1: Write failing display snapshots**

READY output must contain:

```text
散户激活
开仓方向 LONG ... / SHORT ... / 无效 ...
市场传导
合约概率 UP ... / DOWN ... · 蒙特卡洛 20000 路径
决策建议
模拟区间
结算基准 本轮开盘
首次建议冻结
```

It must not label the result calibrated and must not print the old heuristic structural probability. NOT_READY output must list concrete blockers and omit a fake `50/50`.

**Step 2: Run tests and verify failure**

Run: `cargo test crowd_entry::display --lib`

Expected: FAIL because display still reads `StructuralAdviceV1`.

**Step 3: Implement the display mapping**

Derive FOLLOW/FADE from the most likely activated crowd side and recommended UP/DOWN direction. Keep one card per fixed contract and one compact later-conflict line. Display `simulation_probability` and interval separately from any future calibrated probability.

**Step 4: Run tests and commit**

Run: `cargo test crowd_entry::display --lib`

Expected: PASS.

Commit: `feat: display crowd monte carlo decision evidence`

### Task 8: Verify process isolation and the complete build

**Files:**
- Modify: `tests/crowd_entry_forecast_process.rs`
- Modify: `README.md`

**Step 1: Extend process-isolation tests**

Assert that the standalone command:

- creates only Crowd Entry-owned v3/Monte Carlo files in a fresh output directory;
- never touches the configured shared settlement database;
- contains no Polymarket URL/file argument or second market-data connection;
- remains Research-only and has no execution path;
- emits only one frozen probability per ten-minute window;
- exits on the first SIGINT.

**Step 2: Run focused integration tests**

Run: `cargo test --test crowd_entry_forecast_process`

Expected: PASS.

**Step 3: Update the operator documentation**

Document the unchanged standalone launch command, new output files, correct strike semantics, simulation-probability label, and no-Poly/no-order isolation boundary.

**Step 4: Run full verification**

Run:

```bash
cargo fmt --check
cargo test
cargo build --release
git status --short
```

Expected: formatting clean, all tests pass, release binary builds, and only planned files are modified.

**Step 5: Commit**

Commit: `test: verify isolated crowd monte carlo runtime`
