# Path-Shape Quantile Calibration Design

## Goal

Calibrate only the six Path-Shape excursion quantiles: upper and lower
P50/P80/P95. The experiment attempts to remove the structural sweep's single
coverage blocker without weakening its predeclared 8% fold-phase coverage
tolerance. It remains a historical research validation and does not attach a
model to future OOS or trading.

## Current Evidence

Uncalibrated Path-Shape improves aggregate path Pinball loss by 3.672%, with
5.433% improvement at the 120-second observation and 1.760% at 180 seconds.
All three aggregate chronological folds beat baseline. The model is rejected
because the first fold's 120-second P50/P80/P95 joint coverage is
36.36%/71.21%/92.42%, for 8.333% mean nominal-coverage error versus the
predeclared 8% maximum.

## Calibration Method

Use additive residual quantile calibration. For every observation phase,
excursion side, and quantile level, calculate residuals on a causal calibration
slice:

```text
residual = actual excursion - raw predicted quantile
offset(q) = empirical q-quantile of residuals
calibrated prediction = max(0, raw prediction + offset(q))
```

Sort the three calibrated values to preserve P50 <= P80 <= P95. Do not modify
feature coefficients, touch probabilities, first-side probabilities, extreme
times, data-quality gates, or fixed ten-minute settlement semantics.

## Leakage Boundary

Each existing outer training fold is divided chronologically into:

1. a base-fit segment;
2. one embargoed window; and
3. a trailing calibration segment containing 20% of the outer training
   windows, with a minimum of 40 windows.

The Path-Shape model is fitted only on the base-fit segment. Calibration
offsets are learned only from predictions on the trailing calibration segment.
The existing outer embargo and 33-window validation segment remain completely
unseen until final fold evaluation. Entire fixed ten-minute event windows stay
in one role, including both 120-second and 180-second rows.

The final frozen research artifact uses the same chronology: fit the base model
on the earlier complete windows and estimate offsets on the latest declared
calibration slice. Its cutoff and source identity remain explicit. It is not an
OOS artifact until a separate future-only initialization is approved.

## Validation Gates

Evaluate calibrated and raw Path-Shape predictions on identical outer
validation rows. The calibrated candidate is eligible for later OOS
consideration only if:

- aggregate Pinball improvement versus the featureless baseline is at least 1%;
- the 120-second and 180-second aggregate Pinball losses both beat baseline;
- at least two of three aggregate chronological folds beat baseline;
- every fold-phase mean nominal-coverage error is at most 8%; and
- calibrated aggregate Pinball loss is no more than 0.5% worse than raw
  Path-Shape on the same rows.

No first-side, terminal UP/DOWN, or trade metric participates in selection.
Failure produces explicit `research_rejected` blockers; no gate is changed
after observing real-data results.

## Artifact And Command

Add a separate research-only calibration command under
`ten-minute-path-risk`. Persist one immutable directory containing the frozen
calibrated Path-Shape candidate, calibration offsets and slice identities,
raw-versus-calibrated fold metrics, the dataset manifest, and one calibration
report. The command prints only fixed-ten-minute path metrics and never starts,
stops, or modifies the active PathRisk OOS runtime.

## Safety And Testing

Tests first prove chronological base/calibration/validation isolation, exact
per-phase/side/quantile residual offsets, missing-input compatibility,
monotonic non-negative calibrated quantiles, raw-versus-calibrated comparison,
unchanged selection gates, deterministic identities, immutable persistence,
and direction-neutral CLI output. Focused tests precede real-data training,
format checking, and the full Rust test suite.
