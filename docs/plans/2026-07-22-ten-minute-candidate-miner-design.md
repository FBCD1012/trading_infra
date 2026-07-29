# Ten-Minute Candidate Miner Design

## Goal

Turn the new ten-minute pricing feature stream into auditable research candidates without allowing automatic Paper or Live registration.

## Approaches Considered

### 1. Fixed hand-written buckets

Define permanent thresholds for every continuous feature and reuse the existing microstructure grouping model. This is simple and stable, but the thresholds would encode unverified assumptions and could miss changes in BTC volatility scale.

### 2. Recompute quantiles on every report

Split each report chronologically, derive thresholds from its training segment, and evaluate candidates on the remainder. This is useful for one-off analysis, but candidate identities drift when the report window changes and therefore cannot support persistent frozen validation.

### 3. Calibrate once, freeze bins, then discover and validate

Collect an initial chronological calibration sample, derive quantile boundaries once, persist the boundaries and their hash, and use only later events for discovery. Candidates that pass discovery are frozen with their exact predicates and bin version; only post-freeze windows contribute validation evidence.

This is the selected approach because it preserves strict time ordering and stable candidate identity while keeping the mining process automated.

## Architecture

The new pipeline is independent from the existing microstructure freezer:

```text
ten_minute_pricing_markouts_v1.csv
  -> context-aware loader
  -> immutable feature-bin calibration
  -> constrained candidate generator
  -> per-window evidence + dependence-safe BY-FDR
  -> persistent discovery state
  -> frozen post-discovery validation
  -> QualifiedForReview / RejectedByEvidence
```

The implementation lives under `src/research/ten_minute_candidates/`. It does not encode new branches in `app`, `alpha`, or display code. The existing ten-minute pricing report remains the probability calibration report; the candidate miner is a separate conditional-strategy research surface.

## Candidate Language

Each candidate contains:

- Exact schema, feature, bin, horizon, and payout versions.
- Direction: `Up` or `Down`.
- One to three sorted predicates.
- Categorical predicates for sample phase, flow state, CVD trend, and depth pressure.
- Frozen quantile predicates for continuous base, order-book, and cross-market features.

Default interaction order is two. Order three is configurable but disabled by default to control combinatorial growth.

Candidate observations are deduplicated by ten-minute event cluster. A candidate can contribute at most one outcome per event even if it appears at several snapshots.

## Time Ordering

The state machine has three chronological stages:

1. `CalibratingBins`: only feature distributions are collected. No candidate EV is measured.
2. `Discovering`: bins are immutable. Candidate evidence accumulates across completed two-hour windows.
3. `FrozenValidating`: a nominated candidate stops using discovery evidence; only later windows affect validation.

Configuration or feature-version changes produce a new state version rather than silently combining incompatible evidence.

## Evidence And Multiple Testing

Each completed two-hour window computes:

- Independent ten-minute event count.
- Win rate and fixed `+0.8/-1R` EV.
- A disjoint control set matched on feature availability and the actual trigger phase.
- `edge_vs_baseline`.
- One-sided Fisher exact p-value that includes control uncertainty.
- Benjamini-Yekutieli q-value across all dependent candidate tests in that window.

Nomination requires minimum samples, independent blocks, cross-window positive EV and Edge ratios, and repeated FDR passes. Review requires stricter post-freeze evidence and a positive aggregate bootstrap confidence lower bound. Failed candidates are rejected and free their active slot.

The candidate capacity is enforced while combinations are generated. A window that exceeds it is rejected instead of retaining only the best-ranked conditions. Window boundaries are monotone and non-overlapping, every configured sample opportunity must be present, and a persisted event cluster can never be consumed by a later window. Markout timeliness is recomputed from each row's `lag_ms` under the current input protocol before a window is built.

## Safety

- `auto_register_paper` and `auto_register_live` must both remain false.
- Missing or non-ready source features are unavailable, never converted to zero.
- Cross-market features are eligible only when strict contract alignment says `ready=true`.
- Duplicate windows are idempotent; changed boundaries are rejected.
- State writes are locked and atomic.
- Reports are compressed outside the runtime hot path.

## Runtime Integration

`watch_microstructure_edge.sh` invokes the ten-minute candidate update after each finalized two-hour window. A candidate-mining failure records a warning but does not stop market-data collection or the existing microstructure discovery pipeline.

## Success Criteria

- Calibration events never contribute candidate results.
- Thresholds and candidate hashes remain stable after calibration.
- No future or pre-freeze event enters validation.
- Candidate generation is capped and deterministic.
- Both Up and Down candidates are evaluated with the event-contract payoff.
- No candidate can enter Paper or Live automatically.
