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

## Real-Data Validation Evidence

The frozen validation run used the active historical sources at dataset cutoff
`2026-08-15 06:10:00 CST` (`1786745400000`), source identity
`sha256:68923e78e2290d8af8748fc07396f50035bf89d7ad99e9a878d5ff384c7deef6`,
and calibration identity
`sha256:7ee3ce77252f6f66f2f8bff1be61962405061686cb62867a5ea4c76866665c06`.
The manifest contains 6,775 markout rows, 259,899 microstructure rows, and 602
eligible anchors. The final complete-window chronology contains 291 base-fit
windows, one inner embargo window, and 74 calibration windows.

The three untouched outer folds used the following complete-window roles:

| Fold | Base fit | Inner embargo | Calibration | Outer embargo | Validation |
| --- | ---: | ---: | ---: | ---: | ---: |
| 0 | 175 | 1 | 44 | 1 | 47 |
| 1 | 213 | 1 | 54 | 1 | 48 |
| 2 | 252 | 1 | 64 | 1 | 48 |

Aggregate raw Path-Shape Pinball was `1.788727`, calibrated Pinball was
`1.818029`, and the training-only featureless baseline was `1.836999`.
Calibration therefore retained a `+1.033%` improvement over baseline but
worsened loss by `1.638%` versus raw Path-Shape, exceeding the predeclared
`0.5%` maximum regression.

At 120 seconds, raw/calibrated/baseline Pinball was
`1.876116/1.909541/1.952039`; calibrated predictions beat baseline by `2.177%`
but trailed raw Path-Shape by `1.782%`. Mean calibrated P50/P80/P95 coverage was
`46.8%/75.5%/94.4%`, and the maximum fold-phase coverage error was `6.560%`.

At 180 seconds, raw/calibrated/baseline Pinball was
`1.701337/1.726517/1.721959`; calibrated predictions trailed baseline by
`0.265%` and raw Path-Shape by `1.480%`. Mean calibrated P50/P80/P95 coverage
was `46.8%/79.4%/94.0%`, and the maximum fold-phase coverage error was `5.142%`.

The final frozen residual offsets in bps were:

| Phase | Upper P50/P80/P95 | Lower P50/P80/P95 |
| --- | --- | --- |
| 120 seconds | `+1.7228/+2.8165/+1.5148` | `+0.4749/-0.4837/-2.8776` |
| 180 seconds | `+1.2870/+0.4942/+1.7692` | `+0.8419/+0.3881/-0.6393` |

Two of three calibrated folds beat baseline and every calibrated fold-phase
coverage error stayed below 8%. Selection nevertheless returns
`research_rejected` with
`seconds180_pinball_does_not_beat_baseline` and
`calibrated_pinball_exceeds_raw_tolerance`. The artifact remains research-only
and is not connected to future OOS or trading.

The raw comparator itself had maximum fold-phase coverage error of `4.787%`
at 120 seconds and `4.078%` at 180 seconds on this newer cutoff. Thus additive
calibration is no longer justified by coverage in this validation protocol and
reduces forecast quality. The recommended next experiment is a fresh
current-data structural Path-Shape sweep, not OOS activation of this calibrated
candidate.
