# Cross-Market Probability Guidance Design

## Objective

Add a research and paper-only `XPA-10M` guidance strategy that compares a calibrated Polymarket consensus probability with the system's own historical fair probability, then requires realtime Binance microstructure confirmation before producing a directional recommendation. The strategy never places orders and does not change existing live Alpha selection.

## Decision Semantics

The strategy evaluates a rolling 600-second event-contract outcome with fixed `+0.8R/-1R` payoff. A positive disagreement with Polymarket is not enough to recommend a trade. The internal direction must independently exceed the `55.56%` break-even probability and pass the configured EV threshold.

The output state is one of:

- `CONSENSUS_FOLLOW`: calibrated consensus, internal fair probability, and order-book evidence agree.
- `DIVERGENCE_WATCH`: consensus and the order book disagree, but reversal evidence or EV is insufficient.
- `CONTRARIAN_CONFIRMED`: consensus is extreme, but a fresh and persistent probability reversal, price move, and order-book continuation support the opposite direction with positive fixed-payoff EV.
- `NO_TRADE`: inputs are stale, misaligned, sparse, internally inconsistent, or fail the EV and execution-quality gates.
- `CALIBRATING`: the historical estimator does not yet have enough independent settled samples.

## Inputs

### Polymarket consensus

Use only quotes available at or before the decision timestamp and no older than the configured maximum age. Directional 5-minute and 15-minute contracts are normalized from matched Up/Down pairs after checking contract identity, binary closure, spread, and remaining time.

The discovery sidecar also collects active BTC target-price markets. Each target market is classified as either:

- terminal: price above or below a strike at settlement;
- touch: price reaches a strike before expiry.

Terminal and touch probabilities remain separate. For each relevant target the feature set records strike, distance in bps, expiry, remaining seconds, quote quality, and probability. The target ladder must be directionally monotone; inconsistent ladders are flagged rather than silently treated as reliable probabilities.

### Internal fair probability

Estimate `p_fair` only from samples whose 600-second outcomes settled before the current decision timestamp. Use independent event clusters and hierarchical shrinkage instead of exact sparse combinations:

1. market and direction baseline;
2. Alpha rule and direction;
3. flow state;
4. CVD and depth alignment;
5. volume-profile and market-regime context.

The estimator exposes sample count, effective sample count, backoff level, and calibration readiness. It returns `CALIBRATING` until the minimum independent sample requirement is met.

### Realtime order-book validation

The validation layer consumes structured liquidity facts already produced by the system: execution grade, flow state, CVD trend, depth pressure, price movement, add/cancel/execute behavior, pulling, refill, vacuum, and absorption state. Stale or non-execution-grade liquidity cannot confirm a recommendation.

## Calibration And Edge

The external 10-minute probability is a time-aware calibration of:

- normalized 5-minute Up/Down probability;
- normalized 15-minute Up/Down probability;
- remaining time and overlap with the rolling 600-second target;
- 10-second and 30-second probability changes;
- relevant terminal target-price ladder features;
- relevant touch-probability features, kept under a separate feature family.

The calibration model is fitted only on previously settled records. Before sufficient fitted history exists, the strategy records raw inputs but produces `CALIBRATING`, not a tradable probability.

For a candidate direction:

```text
edge = p_fair - p_market_10m
fixed_payoff_ev = 0.8 * p_fair - 1.0 * (1.0 - p_fair)
                = 1.8 * p_fair - 1.0
```

Default research thresholds are configurable. Initial defaults are `p_fair >= 0.60`, `edge >= 0.05`, and `fixed_payoff_ev >= 0.08R`.

## Extreme Consensus Divergence

An extreme Polymarket probability plus opposite order-book evidence first produces `DIVERGENCE_WATCH`. It can become `CONTRARIAN_CONFIRMED` only when all required evidence is present:

- quotes are fresh and contract timing is aligned;
- the extreme consensus probability is falling across short change windows;
- Binance price has moved in the contrarian direction;
- multi-window CVD and depth behavior persist in that direction;
- the move is continuation, not absorption or a one-snapshot cancel event;
- contrarian `p_fair` and fixed-payoff EV pass their thresholds.

Near-expiry locked contracts and horizon-mismatched target events cannot produce a contrarian recommendation.

## Architecture

- `alpha/cross_market_probability.rs`: pure strategy domain types, hierarchical probability estimator, edge calculation, and four-state evaluator.
- `app/cross_market_probability.rs`: runtime orchestration, as-of Poly snapshot loading, target-ladder assembly, pending 600-second outcomes, persistence, terminal summaries, and CSV output.
- `app/polymarket_probability.rs`: extend public discovery metadata for supported BTC target-price events while retaining the existing collector and quote snapshot contract.
- `config.rs` and `config.yaml`: add a dedicated `cross_market_probability` research configuration section.
- `research/cross_market_probability.rs`: load settled strategy rows and generate compressed out-of-sample reports.

The runtime module may depend on app and feed state; the pure Alpha evaluator may not read files or call network services. Existing live Alpha rules remain unchanged.

## Persistence And Output

Write versioned, append-only research data:

```text
logs/cross_market_probability_signals_v1.csv
logs/cross_market_probability_pending_v1.json
artifacts/research_runs/cross_market_probability_*.json.gz
```

Each row includes decision time, settlement target and actual time, lag, Poly contract identifiers, raw and calibrated probabilities, target ladder summary, internal probability provenance, edge, EV, order-book facts, state, action, blockers, entry price, settlement price, and 600-second result. Writes use the shared CSV writer, compressed rotation, configured storage budget, and SLO reporting.

Terminal output is event-driven: only candidate state changes, registrations, and settlements are printed. It does not emit per-tick noise.

## Validation

- Unit tests cover probability normalization, time alignment, target-market type separation, monotonic ladder validation, no-lookahead training, hierarchical backoff, fixed-payoff EV, and every state transition.
- Integration tests cover extreme Long consensus with temporary divergence, confirmed bearish reversal, stale Poly data, non-execution-grade liquidity, absorption, and insufficient history.
- Persistence tests cover pending restart recovery, 600-second settlement, lag fields, CSV schema rotation, and storage failure SLO behavior.
- Research validation reports clustered sample count, win rate, EV, edge versus baseline, confidence intervals, positive-edge window share, and train/validation consistency.

## Safety Boundary

`XPA-10M` is guidance only. It is not registered as live execution, does not submit Polymarket or exchange orders, and cannot promote itself based on in-sample performance. Promotion requires explicit configuration and a separate governance decision after sufficient out-of-sample evidence.
