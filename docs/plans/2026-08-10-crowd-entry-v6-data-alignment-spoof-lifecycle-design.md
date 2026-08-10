# Crowd Entry V6 Data Alignment And Spoof Lifecycle Design

## Goal

Make the Crowd Entry joint-path data trainable without weakening release gates.
The repair must give v5 and v6 one canonical fixed-hold identity and replace the
saturated one-window spoof flag with causal, side-specific order-lifecycle
facts. Existing runtime logs remain immutable and all new schemas rotate rather
than mix with incompatible history.

## Evidence And Root Causes

The isolated v6.1 audit retained 425 eligible frames from 1,984 state rows, but
only four strictly non-overlapping ten-minute events. Purged walk-forward
training samples were `0, 0, 15, 100`, so the first three folds correctly failed
the 100-sample minimum.

Thirty-nine normalized v5 settlements produced four exact signal timestamp
matches and zero exact `(signal_ts_ms, target_ts_ms)` matches. The four target
differences were 291-358ms because v5 retained signal milliseconds while the
microstructure markout target was formatted at whole-second precision.

The spoof proxy was also constant: every eligible frame had
`suspected_spoof_liquidity=true`, `max_vacuum_score=1`, and
`max_churn_score=0`. The maximum vacuum is saturated by any fully removed small
level, while per-delta churn is structurally zero because one price level cannot
both increase and decrease in the same old/new comparison.

## Considered Approaches

### 1. Nearest-frame matching

Match each v5 row to the nearest v6 frame within five seconds. This would recover
many rows quickly, but it changes the feature cutoff and may select a frame after
the v5 signal. It is rejected because it introduces ambiguous causality and can
create look-ahead leakage.

### 2. Target-only tolerance

Keep exact signal timestamps and accept target timestamps within one second.
This safely repairs the whole-second markout formatting defect, but it leaves
different signal clocks unresolved. It is useful as a compatibility rule, not a
complete identity protocol.

### 3. Canonical opportunity identity plus lifecycle facts

Use one fixed-hold identity for all new records and normalize legacy markout
targets only after validating their tolerance. Track add/cancel/execute behavior
across time at the same side and price instead of inferring spoofing from a
single aggregate maximum. This is the selected approach.

## Canonical Fixed-Hold Identity

Every research forecast and label uses:

```text
opportunity_id
signal_ts_ms
canonical_target_ts_ms = signal_ts_ms + 600_000
```

The dataset loader must parse the recorded markout timestamp, verify that it is
within 1,000ms of the canonical target, and then store the canonical target.
Targets outside that tolerance remain invalid. V5 comparison rows undergo the
same validation and normalization before exact-key matching.

Signal timestamps are never rounded and are never matched to a nearest frame.
Different signal timestamps represent different opportunities. Live dual-shadow
records continue to use their shared `opportunity_id`; historical replay uses the
exact canonical signal/target pair after normalization.

The report must expose separately:

- exact signal matches;
- targets normalized within tolerance;
- complete exact canonical pairs;
- unmatched v5 and v6 rows.

This repairs false mismatches without manufacturing comparisons.

## Order-Lifecycle Facts

Liquidity remains a fact provider, not a trading-decision layer. A stateful
tracker consumes depth tape rows keyed by `(side, price)` and retains a bounded
five-second lifecycle:

```text
first add -> additional refill -> cancellation and/or execution -> expiry
```

For each side, it emits finite continuous facts:

- added quantity;
- cancelled quantity after an observed add;
- executed quantity after an observed add;
- cancellation-without-execution share;
- add-then-cancel churn share;
- short-lifetime withdrawal share;
- lifecycle observation count.

Tiny fully removed levels cannot dominate the aggregate: lifecycle shares are
quantity-weighted by observed added quantity. The raw per-level maximum vacuum
may remain diagnostic but is not a model feature. The existing boolean
`suspected_spoof_liquidity` becomes display-only compatibility output and may be
true only when lifecycle evidence is non-empty and a high continuous threshold
is crossed.

The joint-path state stores bid and ask facts separately. The simulator can then
learn whether withdrawn bid support or withdrawn ask resistance changes future
transitions. No deterministic UP/DOWN shift is applied.

## Versioning And Training

Changing depth feature meaning requires a new depth snapshot and joint-frame
schema. The externally named v6 model advances its internal protocol rather than
silently accepting v6.1 frames. Old logs remain readable by their old schema but
are not mixed into the new candidate dataset.

Candidate training uses continuous lifecycle features and excludes the saturated
boolean, raw maximum vacuum, and old single-delta churn value. Selected features
must have non-zero training variance. A constant selected feature is a candidate
blocker, not a value silently scaled by an epsilon.

Formal promotion still requires:

- four effective purged walk-forward folds;
- at least 200 independently scored OOS events;
- calibrated Brier and Log Loss improvement;
- performance better than the 0.25 Brier baseline;
- complete same-opportunity v5 comparison where required;
- multiple sessions and volatility states;
- no paper or live activation from an unaccepted artifact.

## Failure Handling

- A legacy target outside ±1,000ms is rejected and counted.
- A v5 row with a different signal timestamp is unmatched, never nearest-joined.
- Empty or non-finite lifecycle facts lower data readiness and cannot be labeled
  high-confidence spoofing.
- Candidate generation may fail or remain rejected; it must never overwrite the
  promoted artifact unless all gates pass.

## Test Strategy

1. A dataset test reproduces a 291-358ms target difference and proves it
   normalizes to `signal + 600_000`.
2. A dataset test rejects a target outside the one-second tolerance.
3. A replay test proves different signal timestamps are never nearest-matched.
4. A lifecycle test proves add-then-cancel at the same side/price produces
   non-zero churn.
5. A lifecycle test proves a one-update removal without a preceding observed add
   does not become high-confidence spoof evidence.
6. A weighting test proves a tiny fully removed level cannot saturate the window.
7. A joint-frame test preserves separate bid and ask lifecycle facts and rejects
   stale or post-cutoff data.
8. A training test rejects constant selected features.
9. Focused Crowd Entry and liquidity tests run before formatting and the full
   Rust test suite.

## Scope

This repair changes research data identity, liquidity feature extraction, and
joint-path training inputs. It does not rewrite old CSV files, loosen validation,
promote a candidate, activate paper/live trading, or claim calibrated v6
probabilities before the data gates pass.
