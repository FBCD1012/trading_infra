# Automatic Microstructure Freeze Design

## Goal

Build two logically isolated research lanes over the same settled microstructure facts:

- Discovery continuously searches coarse order-book condition combinations.
- Frozen validation automatically locks qualified candidates and evaluates only later windows.

The system must never register a frozen candidate as Paper or Live without explicit user action.

## Non-Goals

- Do not create another Binance or Polymarket connection.
- Do not duplicate raw order-book or markout storage.
- Do not modify `AlphaRegistry`, `alpha.paper`, or `alpha.live`.
- Do not backfill validation results with discovery-period samples.
- Do not automatically allocate capital or place orders.

## Architecture

The liquidity runtime remains the single fact producer. The existing `microstructure-edge` command
continues to generate broad discovery reports. A new stateful frozen-validation command consumes the
same finalized two-hour window and updates a separate immutable candidate registry and validation
ledger.

```text
settled microstructure markouts
├── discovery report (existing, broad search)
└── freeze update (new, stateful)
    ├── discovery nominations
    ├── immutable frozen candidate registry
    ├── post-freeze validation windows
    └── compressed validation snapshot
```

The freeze update runs after the settlement delay for a predeclared forward window. Processing the
same window twice is idempotent.

## Candidate Signature

Version 1 uses the coarse condition dimensions that produced the current research lead:

```text
flow_state
cvd_trend
depth_pressure
trade_side
vp_10m_position
```

Market session, volatility bucket, and latency bucket remain diagnostics. They are not part of the
frozen signature, so validation can test whether the coarse rule survives across contexts.

The initial manually approved candidate is:

```text
id: MS-CANDIDATE-001
version: 1
flow_state: ImpulseOnly
cvd_trend: Up
depth_pressure: SellStrengthening
trade_side: FollowCvd
vp_10m_position: InsideValueArea
horizon_sec: 600
payout_r: 0.8
```

Every signature has a deterministic condition hash. A changed condition must create a new candidate
ID and a new freeze boundary.

## Automatic Nomination And Freeze

A discovery candidate becomes eligible for automatic freeze when all configured gates pass:

```text
active two-hour windows >= 3
distinct 10-minute blocks >= 20
deduplicated event clusters >= 50
aggregate condition EV > 0
aggregate edge versus baseline > 0
positive-EV window ratio >= 0.50
positive-edge window ratio >= 2/3
flow_state != Unavailable
```

Automatic freeze is a research operation, not a strategy promotion. The candidate receives status
`FrozenValidating`, and `frozen_at` is the end of the nomination window. Validation starts only with
a later complete forward window whose start is at or after `frozen_at`.

The number of active automatically frozen candidates is bounded. Duplicate signatures are ignored,
and the configured initial candidate always keeps its explicit ID.

## Validation State

The persistent state is a small JSON document written atomically. It contains:

- schema version and update time;
- processed discovery window IDs;
- immutable candidate definitions and condition hashes;
- discovery aggregates used at nomination time;
- post-freeze validation window results;
- cumulative validation totals and review status.

Each validation window records samples, wins, distinct 10-minute blocks, condition EV, same-window
baseline EV, edge versus baseline, data quality counts, and whether absolute EV and edge were
positive. Windows with no matching event are recorded as observed but inactive.

Validation status is informational only:

```text
FrozenValidating
QualifiedForReview
RejectedByEvidence
```

`QualifiedForReview` never changes Alpha stage configuration.

## Validation Gates

The default research-review gates are:

```text
active validation windows >= 30
distinct 10-minute blocks >= 200
deduplicated clusters >= 500
positive-EV window ratio >= 0.70
positive-edge window ratio >= 0.75
aggregate condition EV >= 0.08R
aggregate edge versus baseline >= 0.10R
block-bootstrap lower confidence bounds for EV and edge > 0
```

The implementation reports progress toward these gates. User approval remains mandatory before any
candidate is represented in Paper or Live configuration.

## Storage

Configuration controls the paths:

```text
logs/frozen_microstructure_validation_v1.json
artifacts/research_runs/frozen_validation/frozen_validation_{timestamp}.json
```

The state file stays uncompressed because it is small and updated atomically. Immutable report
snapshots are gzip-compressed by the watcher and pruned under a separate storage budget.

## Failure Handling

- Invalid or mismatched candidate hashes stop the update instead of silently mutating a rule.
- A duplicate window update returns success without changing totals.
- A missing or corrupt state file never falls back to discovery history as validation data.
- Report write failure returns a non-zero exit status and is visible to the supervising script.
- Low-quality or late markouts remain excluded by the existing research quality gates.

## Tests

- Config defaults and YAML overrides parse correctly.
- Pre-freeze windows never enter validation totals.
- The nomination window freezes a qualified candidate but is not counted as validation.
- The next complete window is counted as validation.
- Duplicate window processing is idempotent.
- Changed conditions cannot reuse an existing candidate ID/hash.
- The configured `MS-CANDIDATE-001` is present without touching Alpha stage registries.
- The operational script runs discovery and freeze updates separately and compresses snapshots.
