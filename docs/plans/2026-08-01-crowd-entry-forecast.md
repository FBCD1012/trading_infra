# Isolated Crowd Entry Forecast Implementation Plan

> **For Claude:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task.

**Goal:** Build a standalone Rust CLI that forecasts likely aggressive crowd-entry zones and direction, records independent research samples, and settles each registered forecast at the end of its current wall-clock ten-minute window without affecting any existing strategy process or file.

**Architecture:** Add a `crowd_entry` library module outside `alpha/*`, then expose it through a new `crowd-entry-forecast` CLI branch. The foreground runtime bootstraps from the existing read-only liquidity HTTP service, consumes its NDJSON event stream, polls OI through the existing Binance REST client, maintains command-local forecast state, and instantiates the existing settlement kernel against a command-owned SQLite database and CSV files. Reuse is limited to library code and read-only contracts; no existing Alpha registry, app runtime, settlement dispatcher, process helper, writer, or mutable file is shared.

**Tech Stack:** Rust 2024, Clap, Tokio, Reqwest streaming, Serde, CSV helpers, Rusqlite settlement kernel, existing Binance REST and liquidity service contracts.

**Required workflow:** Use `@trading-system-engineering`, `@superpowers:test-driven-development`, and `@superpowers:verification-before-completion`. The user prohibited subagents. Preserve all unrelated dirty-worktree changes and stage only task-owned files for each commit.

---

### Task 1: Add the isolated CLI contract

**Files:**
- Modify: `src/main/cli.rs`
- Modify: `src/main/dispatch.rs`
- Modify: `src/main/tests.rs`
- Create: `src/crowd_entry/mod.rs`
- Modify: `src/lib.rs`

**Step 1: Write the failing CLI test**

Add a parser test to `src/main/tests.rs`:

```rust
#[test]
fn crowd_entry_forecast_cli_is_a_standalone_command() {
    let cli = Cli::try_parse_from([
        "trading_system",
        "crowd-entry-forecast",
        "--liquidity-url",
        "http://127.0.0.1:8787/v1/liquidity/snapshot",
        "--output-dir",
        "logs/crowd_entry_forecast",
    ])
    .expect("crowd entry forecast CLI should parse");

    assert!(matches!(
        cli.command,
        Command::CrowdEntryForecast {
            config,
            liquidity_url,
            output_dir,
        } if config == "config.yaml"
            && liquidity_url == "http://127.0.0.1:8787/v1/liquidity/snapshot"
            && output_dir == PathBuf::from("logs/crowd_entry_forecast")
    ));
}
```

**Step 2: Run the parser test and verify it fails**

Run:

```bash
cargo test crowd_entry_forecast_cli_is_a_standalone_command --bin trading_system
```

Expected: compilation fails because `Command::CrowdEntryForecast` does not exist.

**Step 3: Add the minimal CLI branch and module stub**

Add this variant to `Command` in `src/main/cli.rs`:

```rust
CrowdEntryForecast {
    #[arg(long, default_value = "config.yaml")]
    config: String,
    #[arg(
        long,
        default_value = "http://127.0.0.1:8787/v1/liquidity/snapshot"
    )]
    liquidity_url: String,
    #[arg(long, default_value = "logs/crowd_entry_forecast")]
    output_dir: PathBuf,
},
```

Create `src/crowd_entry/mod.rs` with a temporary async entry point returning `Ok(())`, export `pub mod crowd_entry;` from `src/lib.rs`, and dispatch only this branch to `crowd_entry::run(...)`. Do not call `app::run` or construct `AlphaRegistry`.

**Step 4: Run the parser test and verify it passes**

Run:

```bash
cargo test crowd_entry_forecast_cli_is_a_standalone_command --bin trading_system
```

Expected: PASS.

**Step 5: Commit only the CLI skeleton**

```bash
git add src/main/cli.rs src/main/dispatch.rs src/main/tests.rs src/crowd_entry/mod.rs src/lib.rs
git commit -m "feat: add isolated crowd entry forecast command"
```

### Task 2: Add command-owned configuration and path isolation

**Files:**
- Create: `src/config/crowd_entry.rs`
- Modify: `src/config.rs`
- Modify: `src/config/tests.rs`
- Create: `src/crowd_entry/recorder.rs`
- Modify: `src/crowd_entry/mod.rs`

**Step 1: Write failing defaults and overlap tests**

Add tests that assert:

```rust
#[test]
fn crowd_entry_defaults_are_research_only_and_isolated() {
    let config = Config::default();
    assert_eq!(config.crowd_entry_forecast.oi_poll_interval_secs, 5);
    assert_eq!(config.crowd_entry_forecast.max_snapshot_age_ms, 2_000);
    assert_eq!(config.crowd_entry_forecast.registration_score, 70);
    assert!(!config.crowd_entry_forecast.allow_paper);
    assert!(!config.crowd_entry_forecast.allow_live);
}

#[test]
fn output_layout_rejects_existing_settlement_database() {
    let config = Config::default();
    let error = CrowdEntryOutputLayout::resolve(
        Path::new("logs"),
        &config,
    )
    .expect_err("shared settlement path must be rejected");
    assert!(error.to_string().contains("overlaps existing runtime output"));
}
```

**Step 2: Run the tests and verify they fail**

Run:

```bash
cargo test crowd_entry_defaults_are_research_only_and_isolated
cargo test output_layout_rejects_existing_settlement_database
```

Expected: FAIL because the configuration and output layout do not exist.

**Step 3: Implement dedicated configuration and resolved output paths**

Define a serde-defaulted `CrowdEntryForecastConfig` containing only operational research thresholds:

```rust
pub struct CrowdEntryForecastConfig {
    pub oi_poll_interval_secs: u64,
    pub oi_stale_after_secs: u64,
    pub max_snapshot_age_ms: i64,
    pub max_settlement_lag_ms: i64,
    pub registration_score: u8,
    pub conflict_score_gap: u8,
    pub zone_half_width_bps: f64,
    pub allow_paper: bool,
    pub allow_live: bool,
}
```

Keep both promotion flags hard-defaulted to `false` and reject `true` during command startup. Add `CrowdEntryOutputLayout` that derives exactly:

```text
<output_dir>/forecasts_v1.csv
<output_dir>/settlements_v1.csv
<output_dir>/settlement_control_v1.sqlite3
```

Resolve parent aliases and symlinks before comparing these paths with all configured alert, research, Polymarket, settlement, wall-state, and sample paths. Refactor the existing path-normalization helper into a reusable read-only helper only if necessary; do not weaken archive safety.

**Step 4: Run the focused config/path tests**

Run:

```bash
cargo test crowd_entry_defaults_are_research_only_and_isolated
cargo test output_layout_rejects_existing_settlement_database
cargo test config::tests
```

Expected: PASS.

**Step 5: Commit the isolated configuration**

```bash
git add src/config.rs src/config/crowd_entry.rs src/config/tests.rs src/crowd_entry/mod.rs src/crowd_entry/recorder.rs
git commit -m "feat: isolate crowd entry forecast storage"
```

### Task 3: Define fixed-window and forecast domain types

**Files:**
- Create: `src/crowd_entry/forecast.rs`
- Modify: `src/crowd_entry/mod.rs`
- Test: inline tests in `src/crowd_entry/forecast.rs`

**Step 1: Write failing fixed-window and identity tests**

Cover a mid-window signal, an exact boundary, and stable zone normalization:

```rust
#[test]
fn target_is_current_wall_clock_window_end() {
    assert_eq!(window_target_ms(1_600_000), 1_800_000);
}

#[test]
fn exact_boundary_targets_the_next_window() {
    assert_eq!(window_target_ms(1_800_000), 2_400_000);
}

#[test]
fn insignificant_price_jitter_keeps_zone_identity() {
    let a = ZoneBand::normalized(68_200.0, 5.0).unwrap();
    let b = ZoneBand::normalized(68_200.2, 5.0).unwrap();
    assert_eq!(a.id_component(), b.id_component());
}
```

**Step 2: Run and verify failure**

```bash
cargo test crowd_entry::forecast::tests
```

Expected: FAIL because domain types are missing.

**Step 3: Implement minimal domain types**

Define `ForecastDirection`, `ForecastState`, `ZoneSource`, `ZoneBand`, `ZoneId`, `ForecastId`, `IntentScores`, `ForecastDraft`, and `RegisteredForecast`. Use the existing fixed ten-minute constant and this target function:

```rust
pub fn window_target_ms(signal_ts_ms: i64) -> i64 {
    const WINDOW_MS: i64 = crate::event_contract::SETTLEMENT_HORIZON_SECS as i64 * 1_000;
    signal_ts_ms.div_euclid(WINDOW_MS) * WINDOW_MS + WINDOW_MS
}
```

Make IDs deterministic from `window_start_ms + normalized band + source + direction`. Validate finite positive prices and nonnegative timestamps.

**Step 4: Run domain tests**

```bash
cargo test crowd_entry::forecast::tests
```

Expected: PASS.

**Step 5: Commit**

```bash
git add src/crowd_entry/mod.rs src/crowd_entry/forecast.rs
git commit -m "feat: define crowd forecast identities"
```

### Task 4: Build deterministic candidate-zone planning

**Files:**
- Create: `src/crowd_entry/zones.rs`
- Modify: `src/crowd_entry/mod.rs`
- Test: inline tests in `src/crowd_entry/zones.rs`

**Step 1: Write failing zone-source tests**

Construct a small `LiquidityApiSnapshotV1` fixture with range high/low, window high/low, current price, and a 600-second volume profile. Assert that planning returns normalized round, range, and volume-profile zones, deduplicates overlaps, and preserves multiple distinct zones.

**Step 2: Run and verify failure**

```bash
cargo test crowd_entry::zones::tests
```

Expected: FAIL because `plan_zones` is missing.

**Step 3: Implement the minimal planner**

Start only with facts already available in `LiquidityApiSnapshotV1`:

```rust
pub fn plan_zones(
    snapshot: &LiquidityApiSnapshotV1,
    half_width_bps: f64,
) -> anyhow::Result<Vec<CandidateZone>>
```

V1 sources are round/half-round prices, range high/low, window high/low, and 600-second POC/VAH/VAL/HVN where present. Deduplicate by normalized band and merge source reason codes. Do not add inferred liquidation positions or Alpha rule output.

**Step 4: Run planner tests**

```bash
cargo test crowd_entry::zones::tests
```

Expected: PASS.

**Step 5: Commit**

```bash
git add src/crowd_entry/mod.rs src/crowd_entry/zones.rs
git commit -m "feat: plan crowd entry price zones"
```

### Task 5: Extract auditable features and intent scores

**Files:**
- Create: `src/crowd_entry/features.rs`
- Create: `src/crowd_entry/intensity.rs`
- Modify: `src/crowd_entry/mod.rs`
- Test: inline tests in both new files

**Step 1: Write failing feature-quality tests**

Test at least these cases:

- aggressive buy flow, rising OI, and ask-side withdrawal increase long score;
- aggressive sell flow, rising OI, and bid-side withdrawal increase short score;
- stale OI contributes zero rather than a directional default;
- stale liquidity blocks registration eligibility;
- equal strong long/short evidence produces a conflict state;
- every positive contribution emits a reason code.

**Step 2: Run and verify failure**

```bash
cargo test crowd_entry::features::tests
cargo test crowd_entry::intensity::tests
```

Expected: FAIL because feature extraction and scoring are missing.

**Step 3: Implement a versioned, bounded score**

Define `ZoneFeaturesV1` from observable fields only and a pure scorer:

```rust
pub const INTENSITY_VERSION: &str = "crowd_entry_intensity.v1";

pub fn score_intent(
    features: &ZoneFeaturesV1,
    registration_score: u8,
    conflict_gap: u8,
) -> IntentAssessment
```

Keep weights explicit constants, clamp each side to `0..=100`, and return `LONG`, `SHORT`, `CONFLICT`, or `NONE`. Do not serialize a probability field. Include blockers for stale snapshot, missing trade flow, invalid current price, and insufficient remaining-window time.

**Step 4: Run focused tests**

```bash
cargo test crowd_entry::features::tests
cargo test crowd_entry::intensity::tests
```

Expected: PASS.

**Step 5: Commit**

```bash
git add src/crowd_entry/mod.rs src/crowd_entry/features.rs src/crowd_entry/intensity.rs
git commit -m "feat: score directional crowd entry intent"
```

### Task 6: Implement the single-registration latest-state engine

**Files:**
- Modify: `src/crowd_entry/forecast.rs`
- Test: inline tests in `src/crowd_entry/forecast.rs`

**Step 1: Write failing lifecycle tests**

Add tests proving:

```rust
#[test]
fn threshold_chatter_registers_same_forecast_once() { /* 69 -> 72 -> 68 -> 75 */ }

#[test]
fn distinct_zones_in_same_window_are_both_retained() { /* A and B */ }

#[test]
fn opposing_strong_sides_are_retained_as_conflict() { /* long=78 short=76 */ }

#[test]
fn registration_freezes_contract_but_path_keeps_updating() { /* immutable draft + MFE/MAE */ }
```

**Step 2: Run and verify failure**

```bash
cargo test crowd_entry::forecast::tests
```

Expected: FAIL on missing lifecycle behavior.

**Step 3: Implement `ForecastBook`**

Use a map keyed by stable `ForecastId`. Before registration, replace the current candidate state with the latest assessment. At first eligible crossing, emit one `ForecastRegistration`. After registration, reject contract mutation and update only observed direction, high/low path, confidence history, and terminal display state. Never use a cooldown timer as the identity mechanism.

**Step 4: Run lifecycle tests**

```bash
cargo test crowd_entry::forecast::tests
```

Expected: PASS.

**Step 5: Commit**

```bash
git add src/crowd_entry/forecast.rs
git commit -m "feat: freeze crowd forecasts per event window"
```

### Task 7: Add the read-only liquidity and OI client

**Files:**
- Modify: `Cargo.toml`
- Modify: `Cargo.lock`
- Create: `src/crowd_entry/client.rs`
- Modify: `src/crowd_entry/mod.rs`
- Test: inline tests in `src/crowd_entry/client.rs`

**Step 1: Write failing HTTP-contract tests**

Use a local Axum test server to prove:

- `/health` must pass before startup;
- snapshot URL is converted to the matching `/health` and `/events` URLs;
- NDJSON is decoded one complete event per line across arbitrary byte chunks;
- a disconnect reports `Disconnected` and never invokes a restart hook;
- OI timestamps older than the configured age are marked stale.

**Step 2: Run and verify failure**

```bash
cargo test crowd_entry::client::tests
```

Expected: FAIL because the client does not exist.

**Step 3: Implement the minimal read-only client**

Enable Reqwest's `stream` feature. Reuse `LiquidityApiSnapshotV1`, `LiquidityApiEventV1`, `LiquidityServiceHealthV1`, and `BinanceRestClient::fetch_open_interest`. Parse the existing `application/x-ndjson` event stream without changing the liquidity service.

Do not open Binance depth, aggTrade, or bookTicker WebSockets. Do not import `liquidity::runtime` or any process helper.

**Step 4: Run client tests**

```bash
cargo test crowd_entry::client::tests
```

Expected: PASS.

**Step 5: Commit**

```bash
git add Cargo.toml Cargo.lock src/crowd_entry/mod.rs src/crowd_entry/client.rs
git commit -m "feat: consume liquidity service read only"
```

### Task 8: Add independent forecast CSV delivery

**Files:**
- Modify: `src/crowd_entry/recorder.rs`
- Test: inline tests in `src/crowd_entry/recorder.rs`

**Step 1: Write failing append/idempotency tests**

Test that `forecasts_v1.csv`:

- writes the versioned header once;
- appends distinct forecast IDs;
- does not append the same registered forecast twice;
- rotates an incompatible legacy header rather than mixing schemas;
- contains no Alpha rule, stage, Paper, or Live fields.

**Step 2: Run and verify failure**

```bash
cargo test crowd_entry::recorder::tests
```

Expected: FAIL because the recorder is incomplete.

**Step 3: Implement isolated append delivery**

Reuse the existing CSV header policy and a command-local delivery index. The forecast row must include schema/feature/intensity versions, forecast/window IDs, timestamps, entry price, zone band/sources, direction, both scores, confidence, blockers, reason codes, and a compact feature snapshot.

**Step 4: Run recorder tests**

```bash
cargo test crowd_entry::recorder::tests
```

Expected: PASS.

**Step 5: Commit**

```bash
git add src/crowd_entry/recorder.rs
git commit -m "feat: record isolated crowd forecasts"
```

### Task 9: Reuse the settlement kernel with an independent lane and database

**Files:**
- Modify: `src/config/settlement.rs`
- Modify: `src/config/tests.rs`
- Modify: `src/settlement/model.rs`
- Create: `src/crowd_entry/settlement.rs`
- Modify: `src/crowd_entry/mod.rs`
- Test: inline tests in `src/crowd_entry/settlement.rs`

**Step 1: Write failing lane and settlement tests**

Test that:

- `SettlementLane::CrowdEntryForecast` round-trips through `as_str` and `parse`;
- a `10:26:40` forecast targets `10:30:00`, not `10:36:40`;
- the task uses `first-post-boundary-agg-trade.v1`;
- timely evidence delivers one row to `settlements_v1.csv`;
- late evidence records `INVALID_LATE` without win or R values;
- intent correctness and follow/fade outcomes are separate fields;
- the adapter cannot open the configured existing settlement database.

**Step 2: Run and verify failure**

```bash
cargo test crowd_entry::settlement::tests
cargo test settlement_lane_round_trips_all_variants
```

Expected: FAIL because the lane and adapter do not exist.

**Step 3: Implement the independent settlement adapter**

Add `CrowdEntryForecast` to `SettlementLane::ALL`, `as_str`, `parse`, and lane-mode exhaustiveness. Define versioned payload/result types and:

```rust
pub const ADAPTER_VERSION: &str = "crowd_entry_forecast_adapter.v1";
pub const PAYLOAD_VERSION: &str = "crowd_entry_forecast_payload.v1";
pub const RESULT_VERSION: &str = "crowd_entry_forecast_result.v1";
```

Open `CrowdEntryOutputLayout::settlement_database` with a new `SqliteSettlementStore`, construct a command-local `SettlementKernel`, and register only the new adapter in a command-local `AdapterRegistry`. Delivery writes only `settlements_v1.csv`.

Compute:

- observed aggressive-flow direction from frozen, versioned rules;
- `intent_prediction_correct` independently of event price direction;
- event `follow_result_r` and `fade_result_r` only for timely evidence;
- path MFE/MAE from the kernel extrema.

Do not access `config.settlement.database_path` except to reject overlap.

**Step 4: Run settlement tests**

```bash
cargo test crowd_entry::settlement::tests
cargo test settlement::
cargo test config::tests
```

Expected: PASS.

**Step 5: Commit**

```bash
git add src/config/settlement.rs src/config/tests.rs src/settlement/model.rs src/crowd_entry/mod.rs src/crowd_entry/settlement.rs
git commit -m "feat: settle crowd forecasts in isolated lane"
```

### Task 10: Assemble the foreground runtime and first-signal Ctrl-C behavior

**Files:**
- Create: `src/crowd_entry/runtime.rs`
- Create: `src/crowd_entry/display.rs`
- Modify: `src/crowd_entry/mod.rs`
- Modify: `src/main/dispatch.rs`
- Test: inline tests plus `tests/crowd_entry_forecast_process.rs`

**Step 1: Write failing runtime isolation tests**

Create a fake liquidity server and a sentinel process. Assert that the command:

- reads health, snapshot, and events;
- creates files only below its temporary output directory;
- registers multiple distinct zones but not threshold chatter duplicates;
- pauses registration when snapshot age exceeds the limit;
- on the first SIGINT exits within a short bound;
- leaves the fake liquidity server and sentinel process alive;
- emits no call to project start/stop/process-tree scripts.

Do not use broad `pkill`, process-name matching, or cleanup of unrelated PIDs in the test.

**Step 2: Run and verify failure**

```bash
cargo test --test crowd_entry_forecast_process
```

Expected: FAIL because the runtime is not assembled.

**Step 3: Implement the runtime loop**

Startup order:

1. load config and reject Paper/Live flags;
2. resolve and validate isolated output paths;
3. health-check the liquidity service;
4. open command-owned recorder and settlement database;
5. bootstrap the snapshot;
6. start the read-only event stream and bounded OI polling;
7. process events through zones, features, scoring, and `ForecastBook`;
8. register and record newly frozen forecasts;
9. feed new aggregate trades to the command-local settlement kernel;
10. dispatch only the command-local adapter;
11. display the latest ranked zones.

Use `tokio::select!` with `crate::shutdown::wait_for_shutdown()` in this process. On the first signal, stop the loop and return; do not invoke any process helper or wait for another service. Keep persistence synchronous/idempotent at registration and delivery boundaries so shutdown does not require a long background drain.

**Step 4: Run runtime and CLI tests**

```bash
cargo test --test crowd_entry_forecast_process
cargo test crowd_entry::
cargo test crowd_entry_forecast_cli_is_a_standalone_command --bin trading_system
```

Expected: PASS.

**Step 5: Commit**

```bash
git add src/crowd_entry/mod.rs src/crowd_entry/runtime.rs src/crowd_entry/display.rs src/main/dispatch.rs tests/crowd_entry_forecast_process.rs
git commit -m "feat: run isolated crowd entry forecaster"
```

### Task 11: Verify isolation and unchanged strategy behavior

**Files:**
- Modify only if verification exposes a task-owned defect.

**Step 1: Inspect the final dependency boundary**

Run:

```bash
rg -n "AlphaRegistry|app::run|process_tree|start_services|SIGKILL|SIGTERM" src/crowd_entry src/main/dispatch.rs
```

Expected: no matches in `src/crowd_entry`; the dispatch file may contain `app::run` only in the existing `Command::Run` branch.

**Step 2: Inspect output ownership**

Run the command against the test server and then verify that only these mutable artifacts exist:

```text
<temp>/crowd_entry_forecast/forecasts_v1.csv
<temp>/crowd_entry_forecast/settlements_v1.csv
<temp>/crowd_entry_forecast/settlement_control_v1.sqlite3
```

Expected: no existing log, strategy CSV, or settlement database changes.

**Step 3: Run formatting and focused tests**

```bash
cargo fmt --check
cargo test crowd_entry::
cargo test --test crowd_entry_forecast_process
```

Expected: all pass.

**Step 4: Run the full Rust suite**

```bash
cargo test
```

Expected: all tests pass. Record the exact test count and any ignored tests; do not summarize a partial run as the full suite.

**Step 5: Review the worktree diff**

```bash
git status --short
git diff --check
git diff --stat HEAD~10..HEAD
```

Expected: only planned task files are included in the implementation commits; unrelated user changes remain untouched.

**Step 6: Final handoff**

Report:

- the exact command to run;
- that it is a foreground single process;
- that one Ctrl-C exits only the command;
- the three isolated output paths;
- the fixed wall-clock ten-minute settlement semantics;
- the focused and full test evidence;
- that existing strategy behavior was not changed.
