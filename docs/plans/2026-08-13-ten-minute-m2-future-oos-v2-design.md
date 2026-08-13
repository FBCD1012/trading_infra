# Ten-Minute M2/M3 Future OOS v2 Design

## Goal

Correct the M2 dataset settlement-lag contract, freeze a new v2 discovery
model family, and continuously score strictly future M2/M3 events without
changing Alpha, Paper, Live, Crowd Entry, or existing ten-minute pricing
decisions.

## Root Cause

The ten-minute pricing producer writes `timely=true` when settlement lag is at
most the configured `ten_minute_pricing.max_markout_lag_ms`. The active and
default producer contract is 5,000 milliseconds. The M2 dataset independently
defaulted to 1,000 milliseconds, so valid rows such as a 1,289-millisecond
settlement were accepted upstream and rejected downstream as
`late_settlement`.

This is a protocol mismatch, not a stopped collector or a reason to weaken
market-data freshness gates.

## Considered Approaches

1. Keep the 1,000-millisecond M2 gate. This preserves v1 byte compatibility
   but continues discarding settlements that satisfy the source contract.
2. Trust only the CSV `timely` field. This recovers rows but makes the effective
   threshold implicit and vulnerable to unnoticed upstream configuration
   changes.
3. Use an explicit 5,000-millisecond M2 gate, require both `timely=true` and a
   lag inside that gate, persist the tolerance in the dataset protocol, and
   freeze a new v2 cohort. This is the selected approach.

## Dataset v2 Contract

- The default and CLI-visible maximum settlement lag is 5,000 milliseconds.
- A settlement is eligible only when `timely=true`, `lag_ms` is finite and
  non-negative, and `lag_ms <= max_markout_lag_ms`.
- Dataset provenance records all three causal tolerances: settlement lag,
  snapshot age, and M0 anchor delay.
- The corrected dataset uses a new schema/cohort identity and never overwrites
  the v1 discovery artifacts.
- Snapshot causality, execution-grade, freshness, fixed-boundary label, flat
  exclusion, deduplication, and no-Polymarket-feature rules remain unchanged.

## Frozen v2 Model

Rebuild the corrected discovery dataset from immutable source snapshots and
train the same predeclared candidates:

- `m2_z_only.v2`
- `m2_z_momentum.v2`
- `m3_distance_shadow.v2`

No feature search or coefficient update occurs inside the future OOS loop. The
new training cutoff is the maximum target settlement time admitted to the v2
discovery dataset. All events at or before that cutoff remain discovery data.

## Future OOS State Engine

Add a standalone research command group with three operations:

- `init`: bind the three frozen v2 models, their identities, protocol hash,
  training cutoff, source paths, and release requirements into a new output
  directory.
- `update`: rebuild a causal view from current source logs, admit only events
  whose observation and target times are strictly after the frozen cutoff,
  score each event once with the matching frozen model, append newly admitted
  predictions, and atomically replace state and report files.
- `status`: read the current report without changing state.

The independent unit remains one aligned ten-minute event per candidate phase.
Restarting or replaying an update must not duplicate events. Models never
retrain during `update`.

## Artifacts

The v2 discovery artifacts live under a new versioned research directory. The
future OOS directory contains:

- a frozen identity/state JSON file;
- an append-only event CSV containing candidate, event ID, observation time,
  target time, predicted UP probability, label, session, volatility regime,
  and model identity;
- an atomic report JSON containing sample counts, Brier, Log Loss, AUC,
  calibration statistics, high-confidence errors, slice coverage, bootstrap
  intervals, blockers, and readiness;
- a lock file preventing concurrent updates.

Input logs are read-only. Existing v1 artifacts are never modified.

## Release Gates

Each candidate remains non-actionable until its sealed future cohort has:

- at least 1,000 independent events;
- at least two market sessions and two volatility regimes, with explicit slice
  counts;
- Brier and Log Loss better than fixed 0.5 and the frozen training-rate
  baseline;
- a block-bootstrap 95% Brier-improvement interval strictly above zero;
- calibration intercept within -0.1 to 0.1 and slope within 0.8 to 1.2;
- at least 50 high-confidence observations and wrong-rate no greater than 20%.

Passing these gates changes only research readiness. `actionable` remains
false until a separate reviewed integration explicitly changes execution
behavior.

## Runtime And Failure Handling

A shell supervisor invokes `update` and `status` once per minute using a
prebuilt release binary. It validates paths and interval arguments, forwards a
single termination signal, and does not compile or retrain in the loop.

Malformed source rows are counted rather than fatal when safe to skip. An
identity mismatch, model mismatch, protocol mismatch, future leakage,
concurrent writer, or attempted output reuse fails closed with a specific
error. Atomic replacement prevents partial state/report files.

## Testing And Verification

Tests first reproduce the 1,289-millisecond false rejection. Additional tests
cover the explicit tolerance in provenance, strict post-cutoff admission,
model/phase matching, prediction determinism, idempotent updates, lock
exclusion, append behavior, metric calculations, release blockers, CLI wording,
and launcher syntax. Verification includes a corrected real-data v2 replay,
one future-OOS update, focused tests, formatting, the complete Rust suite, and
an isolation diff proving Alpha, Paper, Live, Crowd Entry, and configuration
behavior did not change.

## Corrected v2 Freeze (2026-08-13)

The corrected release pipeline copied the active inputs into an immutable
snapshot at 11:28:58 +0800 and trained only from those copies:

- markouts: 5,832 rows,
  SHA-256 `36a0ea65cb40dcd295476cad1b099584148d4335979138cc54cb5cbfb5caa7d7`;
- microstructure: 163,121 rows,
  SHA-256 `8130fe92e681a20b931d3c0c5c4fc8903a6da5a38ff161737938a918d35168c4`;
- independent timely settlements: 1,427;
- events with an eligible M2 or M3 causal snapshot: 371;
- dataset rows: 557;
- frozen cutoff: `1786591200000`, or 2026-08-13 11:20:00 +0800.

The explicit 5,000-millisecond contract reduced `late_settlement` rejections
to 98. It did not change the 2,000-millisecond causal snapshot-age gate or the
10,000-millisecond M0-anchor gate.

Expanding walk-forward discovery results from the corrected snapshot:

| Candidate | Events | Brier | Log Loss | AUC | Brier improvement 95% CI |
| --- | ---: | ---: | ---: | ---: | ---: |
| `m2_z_only.v2` | 168 | 0.226395 | 0.651265 | 0.686366 | -0.006111 to 0.047664 |
| `m2_z_momentum.v2` | 168 | 0.227453 | 0.656944 | 0.686650 | -0.007090 to 0.046011 |
| `m3_distance_shadow.v2` | 149 | 0.189844 | 0.561518 | 0.801924 | 0.023750 to 0.102518 |

The M2 intervals still cross zero. The M2 high-confidence wrong rates are 22%
and 24%. M3 retains a positive Brier-improvement interval and a 19.05%
high-confidence wrong rate, but its calibration slope is 1.5827. These are
discovery results only and remain non-actionable.

The future-OOS state was initialized against the active append-only sources at
the frozen cutoff. Its first update admitted zero events, confirming that no
historical event leaked into the future cohort. The minute supervisor now runs
`update` and read-only `status` with frozen weights. Outputs are:

- discovery artifacts:
  `artifacts/research_runs/ten_minute_m2_v2_20260813`;
- sealed future OOS:
  `/Users/dongqing/trading_system/logs/ten_minute_m2_future_oos_v2`.
