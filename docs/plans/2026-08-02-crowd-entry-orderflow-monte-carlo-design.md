# Crowd Entry Order-Flow Monte Carlo Design

## Goal

Replace the current uncalibrated linear `50% +/- score` structural probability with an isolated, research-only Monte Carlo estimator for the fixed BTC ten-minute event contract.

The estimator must answer two separate questions:

1. What is the simulated probability that crowd-like aggressive opening flow becomes LONG, SHORT, or remains inactive?
2. Given that order-flow path and the observable book response, what is the simulated probability that the fixed ten-minute contract settles UP or DOWN?

It must not consume Polymarket data, open orders, register an Alpha rule, mutate another strategy, or recalculate a frozen recommendation within the same ten-minute contract.

## Correct Event Label

The event outcome is defined by the fixed wall-clock bucket:

```text
UP   when settlement_price > window_open_price
DOWN when settlement_price < window_open_price
FLAT when settlement_price = window_open_price
```

`window_open_price` is the first valid Binance aggregate trade at or after the ten-minute boundary. `settlement_price` follows the existing timely boundary-trade protocol.

The first Crowd Entry signal price remains useful as the manual observation/entry snapshot, but it is not the event-contract strike. Existing v2 files retain their historical semantics; the corrected Monte Carlo lane uses new versioned files.

## Reductionist Simulation

The simulation generates order flow before it generates price. A plain geometric Brownian motion is not sufficient because it removes the behavior the strategy is intended to test.

For every frozen contract, the estimator runs a deterministic number of paths from the first eligible signal time to the fixed target time. Each path has four stages.

### 1. Crowd-flow activation and direction

Build recent empirical buy and sell processes from aggregate trades:

- aggressive buy/sell arrival rates;
- 10-second versus 60-second acceleration;
- empirical trade-size marks;
- signed 60-second CVD;
- short-horizon clustering/burst ratio;
- whether price is inside the planned crowd-entry zone;
- fresh OI expansion when available.

The first implementation uses a bounded self-exciting approximation rather than a fully fitted Hawkes process. Recent buy and sell arrival rates are multiplied by observed burst factors and decayed toward the 60-second baseline. Trade sizes are sampled from bounded empirical recent sizes. This keeps the simulator deterministic, testable, and fast enough for the runtime while preserving clustered order arrival.

Each path is classified as simulated LONG flow, SHORT flow, or INACTIVE from its signed future volume and minimum-flow threshold. The fractions across paths produce the crowd-side probabilities.

OI is never used to choose direction by itself. Fresh OI expansion increases the persistence of the already-observed signed flow; missing or stale OI is neutral and is reported as missing data.

### 2. Order-flow price impact

Convert simulated signed aggressive volume into an immediate return using current executable depth:

```text
signed_pressure = (aggressive_buy_qty - aggressive_sell_qty) / usable_depth_qty
impact_bps      = impact_elasticity * signed_pressure
```

`usable_depth_qty` comes from the read-only liquidity snapshot. `impact_elasticity` is estimated from recent observed signed flow and price displacement, bounded to prevent one noisy interval from producing unbounded paths.

Depth pressure and bid/ask withdrawal alter available depth and therefore impact. They do not independently vote for UP or DOWN.

### 3. Absorption, resilience, and background movement

After the immediate impact, every path applies:

- a resilience/decay factor derived from observed replenishment versus withdrawal;
- an absorption factor when large signed flow has produced little price displacement;
- residual returns sampled in short blocks from recent de-meaned price changes;
- bounded jump marks sampled from the same recent data.

Block resampling is preferred over normal noise so volatility clustering and short fat-tail behavior remain visible. If insufficient history exists, the runtime emits `NOT_READY` rather than inventing a high-confidence probability.

### 4. Fixed-boundary outcome

At the fixed target time, classify every path relative to `window_open_price`.

```text
p_crowd_long  = long_flow_paths / valid_paths
p_crowd_short = short_flow_paths / valid_paths
p_inactive    = inactive_paths / valid_paths
p_up_raw      = up_terminal_paths / valid_paths
p_down_raw    = down_terminal_paths / valid_paths
```

Also report conditional behavior:

- `P(follow | crowd long)` and `P(fade | crowd long)`;
- `P(follow | crowd short)` and `P(fade | crowd short)`;
- probability that the initial impact survives to settlement.

## Parameter Uncertainty

One simulation run must not pretend its estimated inputs are exact. Each path samples bounded parameter uncertainty for arrival intensity, impact elasticity, resilience, and residual volatility. The output includes a bootstrap interval across deterministic path batches.

The headline is initially named `simulation_probability`, not `calibrated_probability`. Historical calibration is a later empirical property and cannot be asserted at cold start.

## Determinism And Freeze Semantics

- The seed is derived from the stable Crowd Entry contract ID and estimator version.
- Equal input snapshots produce byte-for-byte equal probability output.
- The estimator runs exactly once on the first eligible snapshot in a ten-minute window.
- The probability, recommendation, strike, seed, and parameter snapshot are frozen in the durable settlement payload.
- Later resonance, reversal, or opposite evidence only updates path records. It never reruns the simulation or changes the recommendation.
- A new wall-clock ten-minute window creates a new independent simulation.

## Advice Semantics

The simulator provides research guidance only:

- recommend UP when `p_up_raw` exceeds the configured research threshold;
- recommend DOWN when `p_down_raw` exceeds the threshold;
- otherwise recommend OBSERVE;
- label FOLLOW or FADE by comparing the recommended contract direction with the most likely simulated crowd side.

The threshold is not proof of profitability. Reports must state the assumed payout and its break-even probability separately.

## Isolation And Ownership

All new ownership remains under `src/crowd_entry/*`:

- pure simulation inputs and engine;
- versioned probability data structure;
- Monte Carlo recorder;
- probability settlement diagnostics;
- Crowd Entry terminal presentation.

The module reuses the existing read-only liquidity event stream, aggregate trades, fixed-window state engine, and Crowd Entry-owned settlement runtime. It does not start another market-data connection, read Polymarket files, enter the Alpha registry, write the shared settlement database, or enable Paper/Live execution.

The Monte Carlo implementation must not alter the behavior of already-running binaries. It is delivered through a newly built binary and new output files.

## Persistence

Add versioned, Crowd Entry-owned outputs:

- `monte_carlo_probabilities_v1.csv`: one frozen simulation and complete parameter snapshot per contract;
- `monte_carlo_settlements_v1.csv`: actual fixed-boundary result, probability error, conditional diagnostics, and timing validity;
- a new settlement payload/result version carrying the corrected window-open strike and frozen Monte Carlo output.

The output layout must reject overlap with configured infrastructure paths. Append and restart idempotency remain mandatory.

## Terminal Output

The contract card replaces the old uncalibrated structural-probability line with a data block:

```text
│ 散户激活   68.4%
│ 开仓方向   LONG 73.1% / SHORT 21.6% / 无效 5.3%
│ 市场传导   跟随 41.8% / 吸收反转 58.2%
│ 合约概率   UP 43.7% / DOWN 56.3% · 蒙特卡洛 20000 路径
│ 决策建议   DOWN · Fade crowd LONG
│ 模拟区间   UP 40.2%–47.1% · 未校准
│ 结算基准   本轮开盘 63012.40 · 固定十分钟
```

If required inputs are missing, show which input is missing and do not present `50/50` as if it were a calculated probability.

## Validation

Every timely contract records a strictly out-of-sample probability made before its outcome. Reports track:

- independent contract count, not zone count;
- Brier score and log loss;
- calibration by predicted-probability bin;
- interval coverage;
- directional win rate and fixed-payout return;
- FOLLOW and FADE performance separately;
- comparison with a no-order-flow volatility baseline;
- simulation version and parameter protocol.

No settled outcome may update the probability of the contract that produced it. Later calibration or parameter estimation may consume only contracts settled before the next signal time.

## Verification

- Unit tests cover deterministic seeds, bounded probabilities, crowd-side classification, depth sensitivity, absorption, resilience, stale OI neutrality, and insufficient-history readiness.
- Contract tests prove one simulation per window and immutable frozen output after later opposite signals.
- Settlement tests prove the window-open strike is used instead of signal price and late evidence is invalid.
- Recorder tests prove new schemas, append behavior, restart idempotency, and output-path isolation.
- Process tests prove no Poly access, no order path, first Ctrl-C exit, and creation of only Crowd Entry-owned files.
- Run focused tests, `cargo fmt --check`, the full test suite, and a release build before integration.
