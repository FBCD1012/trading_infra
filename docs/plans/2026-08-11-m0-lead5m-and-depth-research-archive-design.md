# M0 Lead5m Challenger And Compact Depth Archive Design

## Status

Approved on 2026-08-11. This work remains Research-only and does not enable or
modify Paper, Live, automatic registration, or execution.

## Problem

The active depth delta tape is size-rotated at 256 MiB and retains four gzip
archives. At current event rates this preserves only a few hours and cannot
support the required seven-day causal M0 history. Permanently archiving every
raw depth delta would consume tens of gigabytes per week and increase research
storage pressure.

The Poly two-leg markout stream contains a timely first-five-minute market
quote for most M0 events. It has weak chronological ranking evidence for the
ten-minute outcome, but it is not a ten-minute contract probability: at M0 the
second five-minute leg has not started. The existing exact-contract Poly
challenger must therefore remain distinct.

## Goals

1. Preserve at least seven days of compact causal depth behavior without
   replacing the short-lived raw tape.
2. Produce immutable, restart-safe, hourly gzip partitions with verifiable
   manifests.
3. Add an explicit `Lead5mChallenger` trained from the active first-leg quote
   and the same authoritative M0 labels as the Internal model.
4. Compare Lead5m and Internal only on identical chronological events and keep
   fail-closed no-winner behavior.

## Non-Goals

- Permanent retention of every raw depth price-level delta.
- Treating a five-minute quote as an exact ten-minute probability.
- Mixing Crowd Entry, Alpha-trigger-only, historical v6.1, or incompatible
  schemas into this release.
- Changing current strategy direction, Monte Carlo execution, Paper, or Live.

## Compact Depth Archive

### Ownership

- `liquidity`: aggregate raw depth facts into one-second research records.
- `storage`: publish immutable hourly gzip partitions and manifests.
- `research`: load partitions causally for M0 feature construction.
- `app`: only starts the recorder and surfaces failures/SLO counters.

### One-Second Record

Each UTC second and symbol produces at most one record containing:

- source interval start/end and last exchange/receive timestamps;
- input row and distinct update counts;
- bid/ask add, cancel, and execute quantities;
- bid/ask pulling and refill counts;
- add-then-cancel and cancel-then-refill quantities when available;
- cancel-to-execute ratio and bid/ask cancel asymmetry;
- maximum churn and vacuum scores;
- rapid-execution and suspected-spoof counts;
- dropped-source-row and data-quality indicators.

Quantities remain numeric. Missing execution denominators remain null rather
than becoming zero or infinity. Records use only source rows whose event and
receive timestamps are no later than the record close.

### Partition Contract

Partitions use UTC hour identity:

`artifacts/research_streams/depth_compact_v1/YYYY/MM/DD/HH.csv.gz`

The recorder writes only to a staging file for the active hour. On an hour
boundary or graceful shutdown it:

1. flushes and syncs the staging CSV;
2. validates schema, hour bounds, chronological order, and row count;
3. compresses to a new temporary gzip file;
4. verifies decompression and SHA-256;
5. atomically renames the gzip and manifest into their final names.

An existing final partition is immutable. Identical content is idempotent;
different content for the same hour is a hard error. Restart recovery may
resume the active staging file after validating its header and hour, but never
opens a finalized gzip for append.

The existing raw depth tape and its four size-based archives remain unchanged
for short-horizon diagnostics.

### Retention And Health

The compact stream receives its own configurable root and retention days,
defaulting to seven days. Cleanup operates only on verified, finalized compact
partitions older than the retention boundary. The recorder reports written
seconds, missing seconds, late rows, dropped rows, publish failures, and the
oldest/newest finalized hour through the existing storage SLO mechanism.

## Lead5m Challenger

### Identity

`Lead5mChallenger` is a separate model kind and artifact. Its output means:

> Estimated ten-minute outcome probability conditional on the active first
> five-minute market quote and Internal M0 context.

It is never labelled as an exact Poly ten-minute contract probability.

### Admission And Reconciliation

The canonical builder loads `poly_two_leg_markouts_v4.csv` through the existing
v3 report-row parser and admits only rows that are:

- `sample_phase=M0`;
- timely and `WIN` or `LOSS`;
- uniquely keyed by event cluster;
- from `AggTradeLast` with the fixed settlement protocol;
- target- and outcome-identical to the canonical SQLite M0 core row;
- sampled within the configured M0 capture delay;
- equipped with a finite active-leg probability in `[0, 1]`, non-negative
  quote age, and finite non-negative spread;
- fresh under the configured quote-age limit.

Missing or invalid rows remain explicit admission blockers. They never become
neutral 0.5 values.

### Features

The challenger combines the eligible frozen Internal feature set with:

- active first-leg UP probability;
- quote age in milliseconds;
- active-leg spread;
- optional probability change over 10 seconds;
- optional probability change over 30 seconds.

The five-minute quote is fitted as a feature, not accepted as an already
calibrated ten-minute answer.

### Training And Validation

Lead5m uses the canonical core event ordering and the same 60/20/20 chronology.
It is trained only when every cohort satisfies its configured minimum. Feature
specifications and calibration are frozen from the training cohort using the
same expanding-OOF process as Internal.

Candidate selection requires Lead5m to beat:

- Brier 0.25;
- the training-rate constant benchmark;
- raw structural probability;
- the active five-minute quote itself;
- the selected Internal model on identical event IDs.

Comparisons include Brier and Log Loss and fail closed on missing paired rows.
The final historical 20% remains a historical chronological holdout. Genuine
future OOS begins only after a candidate is frozen.

Lead5m artifacts use a separate path and cannot overwrite the existing exact
Poly or Internal artifact. If no candidate wins, all existing files remain
unchanged.

## Data Flow

```text
raw depth deltas
  -> one-second causal accumulator
  -> active-hour staging CSV
  -> verified immutable CSV.GZ + manifest
  -> M0 5/15/30/60/120-second aggregates

SQLite M0 core + reconciled markout label
  + eligible Internal features
  + reconciled Poly first-leg M0 quote
  -> Lead5m candidate ladder
  -> paired chronological selection
  -> historical holdout
  -> future OOS only after freeze
```

## Error Handling

- Storage compression, verification, or rename errors retain staging data and
  emit degraded SLO state; they do not stop the market stream.
- Out-of-hour and late compact rows are counted and rejected from a finalized
  partition.
- Dataset hash, label, target, duplicate, freshness, or protocol conflicts
  block Lead5m admission and appear in the audit.
- Missing enhancement coverage disables only the challenger. Internal research
  data collection continues.
- No error path silently falls back to a different contract horizon.

## Testing

- deterministic one-second aggregation and boundary behavior;
- restart recovery and hour-boundary finalization;
- gzip readability, manifest hashes, idempotence, and overwrite rejection;
- archive-aware causal loading with no post-M0 rows;
- Lead5m admission, duplicate, stale, target, and outcome rejection;
- identical chronological split and paired-event comparison;
- no-winner preservation of existing artifacts;
- focused liquidity/storage/M0 tests, full Cargo test, and release build.

## Operational Rollout

1. Deploy compact recording without changing any model.
2. Verify at least one complete hour and restart recovery.
3. Accumulate seven days and at least 1,000 M0-aligned enhancement events.
4. Build a new immutable canonical dataset version.
5. Run Lead5m training to temporary artifacts.
6. Freeze only if all paired selection gates pass; otherwise continue
   collection with no artifact replacement.
