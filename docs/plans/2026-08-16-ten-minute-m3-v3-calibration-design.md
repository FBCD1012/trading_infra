# Ten-Minute M3 v3 Calibration Design

## Goal

Create an isolated, research-only calibration candidate for
`m3_distance_shadow.v2` without changing the frozen M3 distance model, the
existing M2/M3 future-OOS directory, or any Alpha, Paper, Live, Crowd Entry, or
Path-Shape behavior.

The candidate corrects systematic probability bias while preserving the raw
M3 ranking signal:

\[
p_{v3} = \sigma\left(a + b\,\operatorname{logit}(p_{M3-v2})\right).
\]

The calibrator is a new model artifact. It is not an edit to the v2 model.

## Current Evidence

At design time the sealed v2 future cohort contains 452 independent events,
including 410 eligible M3 events. M3 remains the strongest cumulative terminal
model, but its calibration intercept and slope are outside the release ranges,
and recent rolling probability quality is weaker than its early cohort. The
current evidence supports testing a calibration-only successor; it does not
support changing the distance feature or adding Path-Shape to terminal
probability.

## Considered Approaches

1. Wait for 1,000 v2 future events before any candidate development. This
   preserves a longer untouched v2 evaluation but delays testing a known
   calibration defect.
2. Refit the M3 distance coefficient and calibration together. This may adapt
   faster, but it mixes signal repair with calibration repair and creates more
   overfitting risk.
3. Keep the frozen M3 distance model unchanged and fit only a chronological
   logit calibration layer. This is the selected approach because it is the
   smallest testable change and leaves AUC/ranking behavior attributable to
   the existing M3 model.

## Scope And Non-Goals

The v3 candidate:

- consumes only settled `m3_distance_shadow.v2` future-OOS events;
- clips input probabilities only for finite logit computation;
- fits a finite, positive-slope Platt/logit calibrator;
- remains `actionable=false` in every artifact and command;
- writes to a new caller-provided directory;
- scores only events strictly after its frozen cutoff;
- compares raw v2 and calibrated v3 on the same event IDs and labels.

The first version does not:

- refit the M3 distance coefficient;
- add M2, momentum, liquidity, spoofing, or Path-Shape inputs;
- overwrite or append to `logs/ten_minute_m2_future_oos_v2`;
- alter the current three-model dashboard;
- register an Alpha rule or enable Paper/Live execution.

## Ownership And Architecture

The feature and inference boundary remains unchanged. The v3 work belongs to
`research/ten_minute_m2` because it owns chronological fitting, model identity,
future-only evaluation, metrics, and readiness. CLI parsing and display remain
thin adapters under `main`.

Add a focused calibration module rather than extending the existing future-OOS
file with a second lifecycle. The module owns:

- the frozen calibration artifact;
- chronological expanding-OOF diagnostics;
- calibration candidate acceptance;
- future paired event state;
- append-only paired CSV persistence;
- paired raw-versus-calibrated reports;
- readiness blockers.

Existing M2/M3 model and future-OOS types remain backward compatible.

## Cohorts And Leakage Control

The source is the append-only v2 future event CSV. Only rows satisfying all of
the following are eligible for calibration:

- candidate is exactly `m3_distance_shadow.v2`;
- model version matches the bound frozen v2 model identity;
- UP probability is finite and inside `[0, 1]`;
- event ID, observation time, target time, and label are present;
- target times are strictly increasing after event deduplication;
- target time is at or before the requested v3 calibration cutoff.

Candidate selection uses expanding chronological OOF predictions. Every OOF
prediction is produced by a calibrator trained only on earlier target times.
The OOF comparison is calibration versus identity/raw M3, never calibration
versus a different event subset.

If the candidate is accepted, the final calibrator is fit on all eligible rows
through the cutoff. All target times at or before the cutoff become v3
development data. They must never appear in v3 future-OOS metrics.

## Candidate Acceptance

The final candidate is created only when expanding-OOF diagnostics show:

- calibrated Brier is strictly lower than raw M3 Brier;
- calibrated Log Loss is strictly lower than raw M3 Log Loss;
- the fitted slope is finite and positive;
- all calibrated probabilities are finite and inside `(0, 1)`;
- the minimum event and fold requirements are satisfied.

Failure writes a diagnostic report with exact blockers but does not write an
accepted model artifact. Identity/raw calibration remains the comparison
baseline; the command must not force a worse calibrator into existence.

## Artifact Contract

The caller supplies a fresh output directory. It contains versioned files with
no shared path with v2:

- `m3_calibration_v3_candidate.json`: accepted immutable model artifact;
- `m3_calibration_v3_training_report.json`: OOF metrics, folds, cutoff,
  blockers, and source identity;
- `m3_calibration_v3_identity.json`: future-OOS protocol, bound v2 model,
  calibrator identity, cutoff, sources, and gates;
- `m3_calibration_v3_events.csv`: append-only paired raw/calibrated predictions
  and labels;
- `m3_calibration_v3_state.json`: atomic future state;
- `m3_calibration_v3_report.json`: paired metrics and readiness;
- a lock file preventing concurrent mutation.

Every persisted structure is `actionable=false`. Identity hashes bind source
paths, source protocol/model versions, cutoff, calibration parameters, and
future requirements.

## Future-OOS Lifecycle

Expose a separate research CLI group with four operations:

- `fit`: run chronological OOF diagnostics and freeze an accepted candidate in
  a fresh directory;
- `init`: bind the accepted artifact, source v2 future events, and release
  requirements into a fresh future-OOS directory;
- `update`: admit and score only newly settled events strictly after cutoff,
  append paired rows once, and atomically refresh state/report;
- `status`: read and print the report without mutation.

The update loop never refits the calibrator. Restart and replay are
idempotent. Events are paired by M3 model version and event cluster ID.

## Metrics And Readiness

Reports compare raw v2 and calibrated v3 on identical future events and
include:

- sample and UP/DOWN counts;
- Brier, Log Loss, AUC, ECE, calibration intercept, and calibration slope;
- high-confidence count and wrong rate;
- session and volatility-regime counts;
- paired Brier and Log Loss deltas;
- block-bootstrap confidence intervals for paired improvement;
- explicit blockers and readiness.

An initial candidate evaluation requires at least 200 paired future events.
Formal research validation retains the 1,000-independent-event requirement and
also requires:

- v3 Brier and Log Loss better than raw v2 on the paired cohort;
- paired Brier-improvement confidence interval strictly above zero;
- ECE no worse than v2;
- calibration intercept inside `[-0.1, 0.1]`;
- calibration slope inside `[0.8, 1.2]`;
- at least 50 high-confidence observations with wrong rate at most 20%;
- required session and volatility coverage;
- no material session slice regression.

Passing changes research readiness only. It never sets `actionable=true`.

## Failure Handling

The workflow fails closed on:

- missing or incompatible v2 identity/model version;
- source path or schema mismatch;
- reused non-empty output directories during fit/init;
- non-finite probabilities or parameters;
- non-positive calibration slope;
- insufficient chronological folds;
- source events at or before cutoff entering future state;
- duplicate paired events;
- concurrent writers;
- atomic persistence failure.

Malformed rows may be rejected and counted only when their omission cannot
alter identity or cohort boundaries.

## Testing And Verification

Implementation follows test-driven development. Focused tests cover:

- logit clipping and deterministic inference;
- chronological expanding-OOF causality;
- candidate rejection when either probability metric worsens;
- positive-slope and finite-parameter validation;
- artifact and identity hashing;
- strict post-cutoff admission;
- paired-event idempotence and append behavior;
- raw-versus-calibrated metric equality on the same IDs;
- release blockers and permanent non-actionability;
- read-only status behavior and CLI wording;
- isolation from existing M2/M3, Alpha, Paper, Live, Crowd Entry, and
  Path-Shape paths.

Verification runs focused M3-v3 tests first, the existing M2/M3 suites next,
then formatting and the complete Rust test suite. A real-data dry run writes
only to a new research directory and reports the exact frozen cutoff and
future sample count.
