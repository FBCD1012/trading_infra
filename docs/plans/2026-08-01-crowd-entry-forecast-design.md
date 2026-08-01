# Crowd Entry Forecast Design

Date: 2026-08-01

## Objective

Add an isolated Rust command that forecasts price zones where aggressive crowd-driven BTC perpetual position initiation is likely to appear, together with the likely initiating direction. The command supports research for fixed ten-minute BTC event contracts without registering or executing any existing Alpha strategy.

The first version is an auditable forecasting algorithm and data collector. It reports directional intensity scores, not calibrated probabilities. A fitted probability model may be introduced only after sufficient independent samples have been collected and frozen validation is possible.

## Prediction Semantics

The command does not reconstruct individual positions and must not claim to observe actual retail accounts. Public aggregate trades and open interest cannot identify every trade as open-long, close-short, open-short, or close-long.

The forecast therefore estimates:

- candidate price zones where aggressive position-initiation behavior is likely;
- whether aggressive buyers or aggressive sellers are more likely to drive the behavior;
- the strength and confidence of that directional intent;
- whether the predicted behavior was subsequently observed;
- the fixed-window event outcome for both follow and fade interpretations.

The initial output uses `long_intent_score` and `short_intent_score`. These values must not be presented as probabilities before calibration.

## Independent Command

The command is a new subcommand in the existing Rust binary:

```text
trading_system crowd-entry-forecast \
  --config config.yaml \
  --liquidity-url http://127.0.0.1:8787/v1/liquidity/snapshot \
  --output-dir logs/crowd_entry_forecast
```

It runs as one foreground process in its own terminal. It does not provide daemonization, automatic startup, background supervision, or process cleanup.

One Ctrl-C stops only this process. The command must never scan, signal, stop, restart, or otherwise manage another process.

## Hard Isolation Contract

The command may reuse code and read-only service contracts, but it must not share mutable runtime ownership with existing strategies.

It must not:

- call `app::run`;
- load or evaluate `AlphaRegistry`;
- register Live, Paper, or Research Alpha decisions;
- write existing strategy CSV files, reports, state files, or databases;
- connect to the existing settlement dispatcher or settlement database;
- read, recover, mutate, or deliver existing pending settlement tasks;
- invoke strategy startup or shutdown scripts;
- create or manage a child-process tree;
- bind the existing liquidity service port;
- send `SIGTERM`, `SIGKILL`, or any other signal to another process;
- restart the liquidity service when it is unavailable.

Code reuse means identical library components and protocols. It does not mean shared processes, writers, queues, database connections, adapters, locks, or files.

## Data Sources And Reuse

The recommended data path is snapshot bootstrap plus the existing liquidity event stream:

1. Read `/v1/liquidity/health` and fail fast if the service is not usable.
2. Bootstrap from `/v1/liquidity/snapshot`.
3. Subscribe read-only to `/v1/liquidity/events`.
4. Reuse the existing Binance REST client to poll open interest at a bounded interval.
5. Maintain only command-local rolling buffers and forecast state.

The command reuses liquidity facts already exposed by the service, including current price, recent aggregate trades, trade-flow state, CVD, depth pressure, volume profiles, order-book status, feed ages, latency, and execution-grade status.

It does not open a second Binance order-book WebSocket or build a second order book. This avoids duplicated feed ownership and resource contention with running terminals.

## Module Ownership

The implementation belongs outside `alpha/*` because it is not an Alpha rule and must not participate in strategy selection.

Proposed module layout:

```text
src/crowd_entry/
├── mod.rs
├── zones.rs
├── features.rs
├── intensity.rs
├── forecast.rs
├── recorder.rs
├── settlement.rs
└── runtime.rs
```

Responsibilities:

- `zones.rs`: deterministic candidate-zone planning;
- `features.rs`: reusable, auditable market facts for each zone;
- `intensity.rs`: versioned long/short intent scoring;
- `forecast.rs`: forecast identity, lifecycle, ranking, and conflict state;
- `recorder.rs`: isolated append-only forecast and settlement CSV delivery;
- `settlement.rs`: command-local settlement adapter and result schema;
- `runtime.rs`: foreground lifecycle, read-only inputs, Ctrl-C, and health handling.

The deterministic zone lifecycle is state planning, not a model. A future calibrated statistical estimator may be called a model only after it is fitted and validated.

## Candidate Zone Planning

Candidate zones may include:

- round and half-round prices;
- recent highs and lows;
- range boundaries;
- breakout and retest levels;
- volume-profile POC, VAH, VAL, and high-volume nodes;
- low-volume boundaries and price-vacuum edges;
- origins of recent impulsive moves;
- recent failed-breakout levels.

Each zone has a stable, deterministic identity derived from its ten-minute window, normalized price band, source type, and direction. Zone normalization prevents insignificant price jitter from creating new samples.

## Directional Intent Scoring

For each candidate zone, the command computes separate long and short intent scores from observable inputs such as:

- distance and time-to-zone;
- approach velocity and acceleration;
- path shape before arrival;
- aggressive buy/sell imbalance;
- CVD level, slope, and acceleration;
- open-interest level, change, and acceleration;
- depth pressure;
- opposite-side withdrawal or replenishment;
- absorption versus price displacement;
- volume-profile position;
- volatility and remaining event-window time;
- feed freshness and data confidence.

The output contains the zone, expected aggressive direction, both scores, confidence, validity, and reason codes. Missing or stale inputs reduce confidence or block registration; they must not be silently converted into positive evidence.

## Forecast Lifecycle

Multiple independent zones may coexist in the same ten-minute window. The command must not discard resonance by keeping only the highest-scoring zone.

Lifecycle rules:

- different zones are retained and settled independently;
- the same zone and direction maintain one latest pre-registration state;
- the same zone must not repeatedly register because its score crosses back and forth around a threshold;
- simultaneous long and short evidence is retained and marked `CONFLICT`;
- formal registration freezes direction, entry evidence, target time, and protocol;
- later market changes update only the recorded path and observed-flow evidence;
- later changes never reset the settlement clock or create another registration for the same forecast identity;
- a new wall-clock ten-minute window creates new forecast identities.

## Fixed Ten-Minute Settlement

Settlement uses the current wall-clock ten-minute event window, not signal time plus 600 seconds.

For a signal at `10:26:40` in the `10:20:00 -> 10:30:00` window, the target settlement time is `10:30:00`.

The target is computed as:

```text
target_ts = floor(signal_ts / 600000) * 600000 + 600000
```

The command reuses the existing settlement kernel behavior and settlement-price protocol. It instantiates its own kernel with:

- a new `CrowdEntryForecast` settlement lane;
- an independent SQLite database;
- an independent adapter registry;
- an independent result adapter;
- trade evidence received through the command's read-only data path.

The settlement evidence is the first valid Binance aggregate trade at or after the target timestamp within the configured lag allowance. Evidence outside the allowance is recorded as untimely and must not be presented as a valid on-time settlement.

The result records both:

- `intent_prediction_correct`: whether the expected aggressive crowd direction was observed;
- `follow_result_r` and `fade_result_r`: the fixed-window event outcomes for later strategy research.

Intent accuracy and event-contract profitability must be reported separately.

## Isolated Persistence

All mutable files live below the command-owned directory:

```text
logs/crowd_entry_forecast/
├── forecasts_v1.csv
├── settlements_v1.csv
└── settlement_control_v1.sqlite3
```

The implementation must validate at startup that these paths do not resolve to any configured existing strategy, research, paper, or settlement output path.

`forecasts_v1.csv` records the original forecast contract and feature evidence. `settlements_v1.csv` records the delivered result, path extrema, timing quality, intent outcome, and follow/fade outcomes. Both files append only. Incompatible schema changes require versioned file rotation rather than mixed rows.

## Failure Behavior

- If the liquidity service is unavailable at startup, report the dependency failure and exit only the new command.
- If the event stream disconnects, pause forecast registration and reconnect locally; never restart the service.
- If OI is stale or unavailable, remove its contribution and lower confidence.
- If required feeds or settlement evidence are stale, record the blocker explicitly.
- If an isolated database or output write fails, stop new registration and exit only the new command.
- Ctrl-C cancels source consumption and exits the foreground command on the first signal without touching another terminal.
- No failure path may call a project startup, shutdown, archive, or process-tree helper.

## Terminal Presentation

The terminal displays current ranked zones and the latest state for each zone without changing forecast behavior. A representative row contains:

```text
zone=68180-68230 direction=LONG long=78 short=31 state=APPROACHING confidence=HIGH
```

The display must label values as scores until probability calibration exists.

## Verification

Focused tests must prove:

- CLI parsing and defaults;
- the command does not construct the main app or Alpha registry;
- current ten-minute window targeting at boundaries and mid-window signals;
- stable zone identities under insignificant price jitter;
- no repeated registration for the same window, zone, and direction;
- simultaneous independent zones are preserved;
- simultaneous opposing evidence produces `CONFLICT` without data loss;
- forecast state freezes after registration while path evidence continues;
- independent database and CSV paths cannot overlap existing outputs;
- stale liquidity and OI are surfaced and block or degrade as designed;
- settlement evidence uses the existing price protocol and timing gate;
- one Ctrl-C exits only the forecast command;
- the liquidity service and existing strategy processes remain alive after forecast-command exit;
- existing Rust tests continue to pass.

Before completion, run focused tests, `cargo fmt --check`, and the full Rust test suite. Strategy behavior is expected to remain unchanged because the new command is not registered with any existing strategy runtime.

## Deferred Work

The following are explicitly deferred until sufficient independent data exists:

- fitted probability calibration;
- Hawkes or other learned arrival-intensity models;
- automatic follow/fade strategy decisions;
- Paper or Live promotion;
- automatic process supervision;
- integration with existing Alpha selection or governance.
