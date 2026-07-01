# Staircase State Transition Research Design

## Goal

Identify which lifecycle transition of a BTC 1m staircase pattern contains durable long or short Alpha. The research must explain market mechanism through historical CVD, OI, and near-book depth changes rather than optimize more static K-line thresholds.

## Event Lifecycle

Each staircase episode is assigned one mutually exclusive state per closed minute:

1. `Formation`: at least two rising pushes, but no validated continuation yet.
2. `Acceleration`: continuation is active and impulse or directional flow is strengthening.
3. `Exhaustion`: price remains elevated while momentum or microstructure support weakens.
4. `FirstBreak`: the first confirmed close below the latest base and structural support.
5. `Retest`: price revisits the broken base after `FirstBreak` without fully reclaiming it.
6. `SecondConfirmation`: the retest fails and price resumes in the break direction.

The detector emits state-entry events only. Remaining in the same state does not create repeated samples.

## Event Window

For every state-entry event, capture `T-5m` through `T+10m` using only records available at each timestamp. Features at T may use data at or before T and must never use future observations.

Derived microstructure features:

- CVD level, 3m/5m slope, acceleration, and price-flow divergence.
- OI 5m change in bps, expansion-to-contraction transition, and price/OI regime.
- `+/-0.20%` depth imbalance level, 3m change, and sign flip.
- Liquidation support only when the local tape explicitly covers the event minute.

## Labels

Long and short labels are generated independently:

- Fixed 10-minute directional settlement.
- `+0.8R before -1R` first-touch outcome with conservative same-candle ties counted as losses.

## Validation

Use chronological discovery/validation separation:

- First 60 days: discovery and quantile analysis.
- Remaining 29 days: untouched validation.

Report every state and direction before testing combinations. A candidate can be proposed only when:

- total samples >= 100;
- validation samples >= 30;
- either fixed-10m performance or first-touch expectancy is positive in both periods;
- discovery and validation effects point in the same direction;
- missing sources are excluded, never filled with zero.

## Boundaries

- Research only; no live or paper registration.
- Existing SSE rules remain unchanged until evidence supports replacement.
- No automatic threshold search over K-line structure.
- Continuous microstructure values are first analyzed by fixed quantile buckets; candidate thresholds are selected only from discovery data.
- Results are written to `artifacts/research_runs/` with source coverage and split statistics.
