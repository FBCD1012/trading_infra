# Crowd Entry Monte Carlo Input Reservoir Design

**Date:** 2026-08-03

## Goal

Make Crowd Entry Monte Carlo inputs stable and auditable without changing or
restarting the shared liquidity service. The Crowd Entry process will accumulate
overlapping short-window trade snapshots into its own bounded recent-trade
reservoir, warm up once after process start, freeze exactly one estimate per
fixed ten-minute contract, and keep subsequent market changes as path evidence
rather than strategy retriggers.

This is runtime state planning and input engineering. It does not introduce a
new fitted strategy model, change other Alpha rules, or place orders.

## Existing Failure

The running shared liquidity service exposes a short slice of recent aggregate
trades. Crowd Entry currently rebuilds every Monte Carlo input directly from the
current slice and requires at least 20 trades, at least 19 return residuals, and
both aggressive sides. A quiet two-second slice often cannot meet those gates.
The blocker set then oscillates as the slice changes, even though the liquidity
engine has a healthy longer internal history.

The feature worktree contains a longer producer window, but the active shared
liquidity process may still be an older binary. Recompiling only Crowd Entry
does not update that process. The design must therefore work with the existing
short producer contract and must not require a shared-service restart.

## Chosen Approach

Crowd Entry owns an in-memory rolling trade reservoir.

Each liquidity snapshot contributes valid aggregate trades. The reservoir:

- deduplicates by aggregate trade identity;
- accepts overlapping snapshots and out-of-order delivery;
- rejects invalid, future-dated, and unusable trade records;
- orders accepted trades by exchange timestamp and identity;
- retains the most recent 60 seconds;
- caps retained history at 4,096 trades;
- exposes an immutable diagnostic snapshot to Monte Carlo input construction.

This approach preserves isolation and reuses the existing liquidity connection.
It does not add another Binance stream, modify the shared HTTP schema, or persist
ephemeral trade history. A restarted Crowd Entry process warms up again for at
most 60 seconds.

## Ownership and Boundaries

The change belongs under `src/crowd_entry/`:

- the reservoir owns trade accumulation and retention;
- the Crowd Entry runtime owns readiness and lifecycle state planning;
- Monte Carlo input construction continues to validate a supplied immutable
  observation;
- recorders own append-only, isolated Crowd Entry output;
- display owns concise terminal rendering and cannot alter readiness or advice.

The change must not modify the behavior of:

- the shared liquidity process or its running configuration;
- Alpha, MSR, S2C, probability, or Polymarket strategies;
- global startup and process-management scripts;
- other strategy settlement lanes or output files.

## Data Flow

```text
shared liquidity snapshot
        |
        v
snapshot trade collector
        |
        v
60-second deduplicated reservoir
        |
        v
readiness diagnostics
        |
        v
frozen Monte Carlo input snapshot
        |
        v
20,000-path simulation -> frozen ten-minute estimate
        |
        v
path tracking -> fixed-boundary settlement
```

Valid trades can still be accumulated while the overall liquidity snapshot is
not execution grade. Registration remains prohibited until depth, price, flow,
and freshness gates are ready. A degraded snapshot never empties valid history.

## Input Readiness

The reservoir reports concrete diagnostics rather than a single opaque blocker:

- retained trade count and required count;
- residual-return count and required count;
- aggressive buy count and quantity;
- aggressive sell count and quantity;
- retained history span;
- oldest and newest trade ages;
- duplicate, invalid, future, and expired rejection counts.

The Monte Carlo input is ready only when existing price and depth gates pass and
all of the following are true:

- retained valid trades are at least `monte_carlo_min_recent_trades`;
- consecutive residual returns satisfy the same sample threshold;
- at least one valid aggressive buy and one valid aggressive sell exist;
- the newest trade is fresh enough for the current snapshot;
- the input target remains the current fixed ten-minute boundary.

The process may remain in warm-up after 60 seconds if the market data still does
not satisfy the gates. It must not fabricate a probability or weaken a gate.
Once the input becomes ready, processing continues normally.

## Runtime State Planning

One Crowd Entry process maintains the following lifecycle:

```text
COLLECTING -> READY -> FROZEN -> TRACKING -> SETTLED
```

- `COLLECTING`: the reservoir is warming or another required market fact is not
  ready.
- `READY`: a complete immutable input snapshot can be constructed.
- `FROZEN`: the first successful Monte Carlo estimate for the current contract
  has been recorded. Its seed, parameters, probabilities, direction, and advice
  cannot change.
- `TRACKING`: live observations update only actual path evidence.
- `SETTLED`: the fixed ten-minute result and observed mechanism are persisted.

Liquidity degradation is an orthogonal availability state, not a transition
back from `FROZEN` to `READY`. Open-interest failure is also orthogonal and is
recorded as an optional-data degradation; it cannot block simulation.

The reservoir persists across ten-minute boundaries and continuously expires
old trades. It warms only after process start, not at every contract boundary.

## One Contract Per Ten-Minute Window

The stable contract identity is derived from symbol, window start, and window
end. Only one Monte Carlo estimate may be frozen for that identity.

At the first eligible observation, every same-snapshot candidate participates in
one batch:

- the strongest complete candidate becomes the primary zone;
- same-direction candidates are retained as resonance zones;
- opposite-direction candidates are retained as initial conflict zones.

No candidate is silently discarded. Later hits, misses, reversals, or zone-score
changes cannot create a second contract or replace the frozen batch.

On restart, the current pending contract is restored from the isolated Crowd
Entry settlement database. An already frozen contract resumes in `TRACKING` and
is not simulated again. If no contract was frozen, the reservoir warms again.
Append-only outputs use the stable contract identity for idempotency.

## Path Conflict Semantics

Path outcomes remain two-dimensional.

Settlement relation:

- follow the initial crowd direction;
- oppose the initial crowd direction;
- flat;
- unresolved.

Observed mechanism:

- direct;
- absorption;
- sweep then reclaim;
- sweep without reclaim;
- none.

Direction is resolved before mechanism. A mechanism label must never override
the terminal settlement direction. For example, a contract that settles against
the crowd after touching the adverse zone and reclaiming the entry zone is
recorded as `OPPOSITE x SWEEP_RECLAIM`, not forced into one lossy label.

Price reversals after freezing update touch order, reclaim state, MFE, MAE, and
terminal path facts. They do not rerun the Monte Carlo simulation.

## Fixed Settlement Semantics

The event-contract outcome uses the fixed window open and fixed ten-minute
boundary:

```text
settlement_price > window_open_price => UP
settlement_price < window_open_price => DOWN
```

The signal price is used only for path measurement, including MFE, MAE, zone
distance, and simulation error. It must never replace the window open in the
event outcome.

## Persistence and Audit Files

All files remain under the user-provided Crowd Entry output directory.

`monte_carlo_input_snapshots_v1.csv` records one frozen input audit row per
contract, including counts, retained span, flow quantities, depths, volatility,
OI availability, seed inputs, and rejection diagnostics.

`monte_carlo_probabilities_v1.csv` records frozen direction probabilities,
confidence intervals, path counts, seed, simulation version, and parameter
snapshot.

`crowd_path_probabilities_v1.csv` records joint and conditional probabilities for
settlement relation and path mechanism.

`crowd_path_settlements_v1.csv` records the fixed-boundary outcome, observed path
facts, realized mechanism, MFE, MAE, lag, and prediction error.

The new audit recorder is append-only and rejects accidental use of another
strategy's output or settlement path. Existing probability and settlement schema
compatibility is preserved.

## Terminal Behavior

Warm-up output is progress, not repeating prose. It is emitted at most once every
five seconds or on a material state transition and contains concrete counts:

```text
[preheat] trades 14/20 | residuals 13/19 | buy 8 | sell 6 | span 7.4s
```

When ready, the runtime prints one frozen card containing:

- contract window and fixed target;
- crowd direction and zones;
- simulated crowd-direction probabilities for long, short, and inactive;
- input sample counts and history span;
- path count, valid count, seed, and confidence interval;
- UP/DOWN probabilities;
- settlement-relation and mechanism probabilities;
- research advice and probability advantage;
- explicit frozen/tracking status.

The primary terminal must not relabel the deterministic intent scores as
probabilities. Replace the raw score line with the existing Monte Carlo crowd
distribution:

```text
│ 散户方向概率   多21.9% / 空39.6% / 未激活38.4% · 模拟未校准
```

The values come directly from `p_crowd_long`, `p_crowd_short`, and
`p_inactive`. They are distinct from the event-contract `p_up` and `p_down`
shown on a separate line. Before rendering, all three values must be finite,
inside `[0, 1]`, and sum to one within the existing probability tolerance. An
invalid or not-ready estimate shows no placeholder probability and remains in
numeric warm-up output.

The original long/short intent scores remain in the isolated forecast and audit
records for later empirical calibration. Removing them from the primary card is
a display-semantic change only; it cannot alter registration, Monte Carlo
parameters, advice, path tracking, or settlement.

After freezing, only meaningful one-time path transitions are printed: first
entry-zone touch, first adverse-zone touch, first reclaim, and settlement.

An unchanged blocker is not repeated. Minor alternation between missing buy and
missing sell is aggregated into the single readiness progress line. OI degraded
and recovered messages are emitted only on state transitions.

## Error and Degradation Handling

- Incomplete execution-grade data prevents new registration but does not erase
  valid accumulated trades.
- Stale or disconnected snapshots preserve the reservoir while its trades age
  out naturally.
- A numerical failure or zero-valid-path simulation cannot freeze a result.
- Failed simulation retries require a changed input fingerprint or a five-second
  backoff.
- An already frozen estimate remains immutable during degradation.
- Settlement continues through the existing isolated SQLite lane and uses the
  configured timely-price protocol.
- No placeholder, fallback, or assumed probability is emitted.

## Process and Shutdown

Crowd Entry remains one operating-system process with internal Tokio tasks. It
does not construct an external child-process tree and does not signal shared
services.

The first `Ctrl-C` stops intake, flushes the module's CSV and SQLite state, and
exits within two seconds. A second signal is not required. Shutdown output is
limited to intake stop, storage flush, and completion.

## Verification

Focused tests must prove:

- overlapping short snapshots accumulate into a stable 60-second reservoir;
- duplicate identities count once;
- out-of-order input is sorted deterministically;
- invalid, future, and expired trades are rejected or removed correctly;
- bilateral aggressive-side and residual gates remain enforced;
- readiness output reports actual counts;
- the frozen card displays Monte Carlo long/short/inactive crowd probabilities
  and never labels raw intent scores as probabilities;
- crowd probabilities are suppressed when absent, invalid, or not normalized;
- 20,000 paths run exactly once per contract;
- simultaneous candidates retain primary, resonance, and conflict zones;
- later signal reversal cannot replace the frozen estimate;
- a new fixed window can create the next estimate;
- restart restores a frozen pending contract without duplicating output;
- execution-grade and OI transitions do not produce repeated output;
- a fixed seed reproduces the same estimate;
- joint and marginal path probabilities remain normalized;
- the fixed window open is the settlement baseline;
- the first `Ctrl-C` completes graceful isolated shutdown.

Run focused module tests first, followed by:

```bash
cargo fmt --check
cargo test
```

## Success Criteria

The active shared liquidity service can continue exposing short trade slices,
while the isolated Crowd Entry command reaches a stable Monte Carlo-ready state
after one startup warm-up. Every fixed ten-minute contract has at most one
auditable frozen input, one estimate, one tracked path, and one settlement. Other
running strategies and terminals are unaffected.
