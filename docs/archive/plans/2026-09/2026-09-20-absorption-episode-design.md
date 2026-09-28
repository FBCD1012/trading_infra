# Absorption Episode Research Layer Design

## Goal

Build one causal, auditable research record that aligns aggressive trades, exact local depth behavior, Wall V2 lifecycle evidence, and subsequent price response. The record is research-only and must not alter collection, runtime readiness, models, or trading behavior.

## Boundaries

- `trading-core` and `trading-runtime` remain unchanged in the first phase.
- `trading-infra` remains the owner of persisted aggTrade, compact depth, and Wall V2 facts.
- `trading-research` owns episode construction, evidence tiers, state interpretation, datasets, and evaluation.
- Public Binance Vision depth is a coarse historical proxy and can never be labelled exact-live depth.

## Protocol

`absorption_episode.v1` identifies one observation cutoff and one pressure direction. It records:

- immutable identity: symbol, cutoff, episode id, feature protocol and source hashes;
- aggressive flow: buy/sell quantity and quote, signed pressure, trade count and source time range;
- impacted side: asks for aggressive buying, bids for aggressive selling;
- exact depth behavior: add, cancel, execution-attributed quantity, pulling/refill counts, churn/vacuum and quality flags;
- optional Wall V2 evidence: wall id/state, visible notional, refill, matched trade, estimated cancellation, freshness and sequence continuity;
- price response: aligned displacement and path length available at the cutoff;
- evidence tier and rejection reasons;
- multi-scale features for 1/3/5/8/13/21/30/60 seconds.

No feature divides price displacement by near-zero pressure. Ratios that require a denominator are nullable and emitted only above a frozen support floor; signed quantity gaps remain the primary facts.

## Causal Alignment

AggTrade and depth are joined by exchange event time. Local receive time is retained for audit but never used to move a fact backward in exchange time. Depth execution attribution is accepted only when the compact row has no source drops, no lateness flag, and the originating runtime declared its consumed trade frontier complete. A wall observation must be at or before the episode cutoff and inside its freshness limit.

For aggressive buys, the impacted liquidity side is `ASK`; for aggressive sells it is `BID`. Refill, withdrawal, execution and wall evidence are always projected onto that impacted side before interpretation.

## States

The protocol permits four interpretations:

- `ABSORPTION_PERSISTENT`: pressure is material, execution is supported, impacted-side liquidity replenishes and does not retreat, while aligned price advance is suppressed.
- `ABSORPTION_WITHDRAWING`: initial absorption evidence exists but impacted-side capacity/refill subsequently weakens or cancels.
- `PRESSURE_BREAKTHROUGH`: pressure is material and price advances with it while impacted-side capacity is consumed or retreats.
- `UNCONFIRMED`: evidence or quality is insufficient, contradictory, or below frozen support.

These are research states, not trade directions. Thresholds must be fitted on training data or explicitly frozen before Future OOS; they are never tuned on the evaluated window.

## Two Evidence Tracks

The exact-local track uses one-second compact depth, aggTrade evidence, and Wall V2 lifecycle. It supports the full protocol but currently has limited calendar coverage.

The historical-proxy track uses Binance Vision aggregate trades and 30-second book-depth snapshots. It supports capacity, imbalance and coarse capacity change only. Refill, cancellation, execution attribution and Wall lifecycle remain missing and must be marked unavailable.

The two tracks may share output field names but never share an evidence tier or silently impute exact fields.

## Validation

- Unit tests prove impacted-side projection, causal cutoffs, nullable unsupported ratios, state precedence, and rejection on quality failures.
- Fixture tests prove one-second rows roll up without double counting across every configured horizon.
- Integration tests build episodes from small immutable aggTrade/depth/Wall fixtures and verify source hashes and deterministic output.
- Evaluation groups by episode/window, applies embargo to overlapping outcomes, and reports support plus uncertainty separately for every evidence tier.
