# Polymarket Alpha Liquidity Context Design

## Goal

Record high-confidence Polymarket states alongside Alpha and microstructure research samples, while requiring liquidity context for any combined confirmation label and leaving live Alpha unchanged.

## Time Alignment

Alpha settles 600 seconds after its own signal. A Polymarket contract settles at a fixed boundary, so contract duration alone is insufficient. Every joined row records:

```text
contract_horizon_secs
contract_end_time_ms
remaining_secs
horizon_overlap
time_bucket
```

For a 600-second Alpha, `horizon_overlap = min(max(remaining_secs, 0), 600) / 600`.

Five-minute contracts use `Early5m` for 240-300 seconds remaining, `Partial5m` for 90-239 seconds, and `Late5m` below 90 seconds. Ten-minute contracts use `Direct10m` for 540-600 seconds, `Partial10m` for 300-539 seconds, and `Late10m` below 300 seconds. Expired, unsupported, or temporally invalid contracts remain unavailable.

The asset configuration may provide an explicit `contract_end_time_ms`. Otherwise v1 infers the next UTC-aligned boundary from the configured 300/600-second horizon and records that the boundary was inferred. Static token rotation remains an operational configuration responsibility in v1.

## Probability And Direction

Each configured YES token declares `supports_direction: Long|Short` and `contract_horizon_secs: 300|600`. A matched midpoint at or above the configurable threshold, default 0.65, becomes `HighProbability`; otherwise it is `NeutralProbability`. Stale, future, and missing quotes remain unavailable.

For Alpha samples, a high-probability token matching the Alpha direction is `SupportsAlpha`; the opposite direction is `ConflictsAlpha`. Five-minute and late-phase states never become direct ten-minute confirmation merely because their absolute probability is high.

## Liquidity Combination

`ResearchSampleRef` carries the source sample's flow state, CVD trend, depth pressure, VP position, and execution grade. The sidecar output records those facts directly.

A combined state is research-only:

```text
PolyLiquidityConfirmed
PolyOnly
LiquidityOnly
PolyLiquidityDivergence
LatePoly
Unavailable
```

`PolyLiquidityConfirmed` requires a valid high-probability quote, Alpha-direction agreement, an eligible time bucket (`Early5m` or `Direct10m`), execution-grade liquidity, `ValidContinuation`, aligned CVD, and aligned depth pressure. Absorption, opposite CVD/depth, or direction disagreement produces divergence rather than confirmation.

## Schema Boundary

The existing Alpha markout and microstructure v3 schemas remain unchanged. `logs/polymarket_research_context_v1.csv` rotates to a legacy archive when the expanded sidecar header is introduced. It remains a normalized research join keyed by `sample_id`.

## Validation

Tests cover all 5m/10m time buckets, overlap calculation, high-probability threshold boundaries, Alpha direction agreement, strict liquidity confirmation, divergence, late-contract suppression, source context propagation, and the existing no-lookahead quote contract.
