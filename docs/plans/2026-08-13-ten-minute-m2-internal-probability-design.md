# Ten-Minute M2 Internal Probability Model Design

## Goal

Build a research-only BTC ten-minute terminal-direction probability model that
produces its first fitted estimate at M2, without using Polymarket quotes and
without changing Alpha, Paper, or Live decisions.

The model must estimate the probability that the Binance settlement price at
the fixed ten-minute boundary is above the window strike. It must not optimize
an entry trigger, first-touch outcome, or a variable holding period.

## Evidence Behind The Design

The historical discovery scan found that M0 order-book and flow combinations
did not materially beat the fixed 0.5 probability baseline. At M2, the most
promising causal factor was the price distance to strike normalized by expected
remaining volatility. Its expanding walk-forward result on 160 historical OOS
events was AUC 0.675 and Brier 0.232, but the block-bootstrap Brier improvement
interval still crossed zero. M2 is therefore a candidate, not a proven model.

At M3, the plain distance-to-strike model was materially stronger on the
inspected history: expanding walk-forward AUC 0.789 and Brier 0.187 on 142
events, with its block-bootstrap Brier improvement interval above zero. M3 is
retained only as an independently scored shadow confirmation because waiting
three minutes conflicts with the desired early-decision advantage.

All inspected historical cohorts are discovery data. They are not sealed OOS
and cannot be used to claim production readiness.

## Scope And Ownership

- `features`: define deterministic, causal M2 feature construction.
- `research`: build datasets, train frozen candidates, perform time-ordered
  evaluation, and write reports and model artifacts.
- `app`/CLI: expose standalone research commands only.
- `alpha`, Paper, Live, Crowd Entry, and existing pricing probability behavior:
  unchanged.

No runtime path may silently fall back to this candidate or present it as a
calibrated trading probability.

## Prediction Protocol

- Instrument: BTCUSDT.
- Window: aligned ten-minute event window.
- Strike: Binance price fixed at the window start.
- Observation time: first valid causal snapshot at M2, with an explicit
  tolerance and age recorded in the dataset.
- Target time: the exact ten-minute window boundary.
- Label: `UP` only when settlement price is strictly above strike; flat, late,
  missing, or ambiguous settlements remain recorded but are excluded from
  scored training rows.
- Data joins: as-of only. Future observations, future-normalized features, and
  post-target corrections are forbidden.
- Independent sample unit: one aligned ten-minute event, not one market frame.

## Frozen Feature Set

The primary model uses one numeric feature:

```text
z_remaining = distance_to_strike_bps
              / (m0_remaining_volatility_bps * sqrt(remaining_secs / 600))
```

The denominator must be finite and strictly positive. Missing or invalid inputs
make the row ineligible; they must never become zero.

The challenger adds one causal feature:

```text
price_change_60s_bps
```

The M3 shadow uses only `distance_to_strike_bps`. Order-book imbalance, CVD,
flow decay, cancellation rate, and suspected spoof fields remain recorded for
future analysis but are excluded from these frozen candidates. The discovery
scan did not show that adding them improved probability quality.

## Model Family

Use L2-regularized logistic regression. Standardization parameters are learned
from the training fold only. Hyperparameter selection is time ordered and may
read only prior training/selection data.

Three named candidates are trained and compared:

1. `m2_z_only.v1`: primary candidate.
2. `m2_z_momentum.v1`: challenger using `z_remaining` and 60-second momentum.
3. `m3_distance_shadow.v1`: later confirmation benchmark.

No per-event online weight update is allowed. A new model version may be fitted
only after a completed evaluation batch, and each artifact records its cutoff,
protocol, feature order, coefficients, scaling statistics, and evaluation
state.

## Evaluation

The trainer must report both a final chronological holdout and expanding
walk-forward predictions. Training, selection, and test boundaries operate on
whole event clusters with an embargo at each boundary.

Required metrics:

- Brier score and improvement versus fixed 0.5.
- Log Loss.
- ROC AUC with an uncertainty interval.
- calibration intercept and slope.
- ECE using predeclared bins.
- high-confidence sample count and error rate.
- sample coverage by session and volatility regime.

The initial historical run is explicitly tagged `discovery_replay`. It can
write only a rejected or provisional research artifact. Formal validation starts
with events whose observation time is strictly later than the frozen training
cutoff.

## Release Gates

Promotion remains disabled until a future sealed OOS cohort satisfies all of
the following:

- at least 1,000 independent scored events;
- multiple market sessions and at least two supported volatility regimes;
- Brier and Log Loss both beat fixed 0.5 and the frozen constant baseline;
- block-bootstrap 95% interval for Brier improvement is above zero;
- calibration slope is within 0.8 to 1.2 and intercept within -0.1 to 0.1;
- no material high-confidence wrong-way concentration;
- the challenger must beat the primary on probability quality, not AUC alone,
  before it can replace it.

Failure of any hard gate preserves the artifact for inspection but marks it
`research_rejected` or `collecting_oos`.

## CLI And Artifacts

Provide a standalone research CLI with separate dataset, train, validate, and
status operations. The status output must clearly distinguish:

- discovery metrics;
- future sealed OOS metrics;
- artifact state;
- whether the probability is actionable (always false in this design).

Artifacts live under a versioned research directory and are written
atomically. Training must never overwrite an accepted artifact. Input files,
cutoff timestamps, hashes, rejection reasons, and metric definitions are saved
for replay.

## Failure Handling

- Missing, stale, invalid, or future data fails the individual row closed.
- Insufficient coverage fails the candidate closed without inventing a
  probability.
- Duplicate events are deterministically deduplicated.
- An incompatible artifact protocol is rejected with a specific error.
- A partial output is never renamed into the final artifact path.

## Testing

Tests must cover causal feature construction, invalid-volatility rejection,
event deduplication, exact settlement semantics, chronological splits,
train-only scaling, deterministic training, artifact compatibility, atomic
writes, release-gate failures, and CLI wording. A real-data dry run and the full
Rust regression suite are required before completion.

