# Ten-Minute Pricing V1 Design

## Goal

Build a parallel ten-minute event-contract pricing pipeline that estimates the probability of the settlement price finishing above the window strike. The new pipeline runs in Research/Shadow only and cannot change existing Live or Paper strategy behavior until explicit approval.

## Migration Boundary

The existing flat technical fields remain available as `legacy_technical.v1` compatibility inputs for current Alpha rules and historical schemas. EMA, RSI, Williams R, Supertrend, 35K structure, Wave, Staircase, Pullback, wick, body, and fakeout fields are forbidden as inputs to the new pricing model.

The first migration phase adds new versioned types and outputs without renaming or deleting existing fields. Physical removal happens only after the new pipeline passes validation and is manually promoted.

## Architecture

The new pipeline has three independently produced feature groups:

1. `TenMinuteBaseFeaturesV1` contains contract geometry, multi-scale returns, realized volatility, path excursions, spot/perpetual relation, and OI state.
2. `TenMinuteOrderBookFeaturesV1` projects event-time liquidity facts from the existing liquidity snapshot: multi-window flow, depth, add/cancel/execute behavior, impact, absorption, refill, vacuum, volume profile, liquidation, and latency.
3. `TenMinuteCrossMarketFeaturesV1` contains as-of Polymarket probability, probability changes, spread, quote age, remaining time, and target-price ladder context.

The Alpha layer merges the three groups into `TenMinutePricingContextV1`. A structural probability benchmark is calculated from distance to strike divided by forecast remaining volatility. Later calibrated models may apply microstructure and cross-market residual corrections, but they must consume only the new versioned context.

## Core Quantities

The contract strike is the ten-minute window open. The pricing target is:

```text
p_up = P(settlement_price > window_open | information available at signal time)
```

The core geometry is:

```text
distance_to_strike_bps = 10000 * ln(current_price / window_open)
z_to_strike = distance_to_strike_bps / remaining_volatility_bps
```

The fixed event-contract payoff is:

```text
EV = 0.8 * p_win - 1.0 * (1 - p_win) = 1.8 * p_win - 1
```

## Data Quality

Missing numeric observations use `Option`, never a synthetic zero. Each feature group carries source timestamps and readiness blockers. All Polymarket joins remain strict as-of joins. Stale, horizon-misaligned, or incomplete inputs can produce research samples but cannot produce an actionable shadow decision.

## Research Outputs

The new pipeline writes independent configurable outputs:

```text
logs/ten_minute_pricing_samples_v1.csv
logs/ten_minute_pricing_markouts_v1.csv
logs/ten_minute_pricing_pending_v1.json
artifacts/research_runs/ten_minute_pricing_*.json.gz
```

Every decision and settlement shares a stable `sample_id`. The output records feature version, model version, signal time, target settlement time, actual settlement time, lag, probability, uncertainty, blockers, result, and realized `+0.8/-1R` payoff.

## Promotion Gate

Promotion is manual and requires at least 500 independent ten-minute events, at least 100 observations per direction, strict time-split and walk-forward validation, Brier improvement over the unconditional baseline, ECE no greater than 0.04, positive out-of-sample EV, a positive block-bootstrap EV lower bound, and stability across independent two-hour windows.

No code path may automatically register the research model as Paper or Live.

