# Ten-Minute M4 Unified Probability Model Design

## Goal

Train one isolated, research-only, phase-aware probability model from causal M2
and M3 observations and real fixed-boundary UP/DOWN settlements. M4 must not
replace, modify, or silently feed any existing M2, M3, v3, Alpha, Paper, Live,
Crowd Entry, or display path.

## Selected Approach

M4 is a single weighted logistic model with explicit phase interactions:

\[
\operatorname{logit} P(UP) = \beta_0 + \beta_1 z + \beta_2 m
+ \beta_3 I_{M3} + \beta_4(z I_{M3}) + \beta_5(m I_{M3})
+ \beta_6 I_{m\ missing}.
\]

Here `z` is the remaining-volatility-normalized distance to strike, `m` is the
causal 60-second price change, and `I_M3` identifies the observation phase.
Missing momentum is encoded explicitly and never silently replaced with an
observed zero.

Direct phase-aware training is preferred over stacking because the old
probabilities contain no new market information. A stacked residual candidate
would transmit old model errors, while a weighted average would only repackage
existing probabilities.

## Frozen Data Contract

The training command receives the active ten-minute markout and microstructure
sources but first copies their bytes into a new immutable run directory. The
snapshot SHA-256 values, row counts, schema versions, and causal tolerances are
part of the M4 dataset identity.

The existing corrected v2 eligibility contract remains intact:

- fixed ten-minute boundary settlement;
- `timely=true` and settlement lag no greater than 5,000 milliseconds;
- observation and all features strictly earlier than settlement;
- snapshot age no greater than 2,000 milliseconds;
- M0 anchor delay no greater than 10,000 milliseconds;
- execution-grade causal snapshot;
- no Polymarket feature or future path field;
- flat and conflicting labels excluded or rejected as declared by the source
  protocol.

M2 and M3 rows sharing one event are retained. Each independent event has total
weight one: two eligible phase rows receive 0.5 each, while a single eligible
phase row receives weight 1.0. Event identity, not row count, controls splits,
metrics, bootstrap sampling, and minimum-sample gates.

## Chronological Roles

The latest 120 complete independent events form a sealed final holdout. They
are chosen before fitting and their labels are inaccessible to feature choice,
normalization, L2 selection, coefficient fitting, and calibration decisions.

Earlier events form the development cohort. Expanding chronological folds fit
normalization and coefficients only on prior settled events, apply an event
embargo at each boundary, and select from the frozen L2 grid
`[0.001, 0.003, 0.01, 0.03, 0.1, 0.3]`. No random row split is permitted.

After selection is frozen, the selected recipe is fit on the complete
development cohort and evaluated once on the sealed holdout. The final frozen
artifact may be fit through the development cutoff only; holdout labels are
never consumed by that artifact.

## Baselines And v3 Role

Every comparison uses identical event-phase rows:

- M2 rows compare with frozen `m2_z_only.v2` and
  `m2_z_momentum.v2` probabilities;
- M3 rows compare with frozen `m3_distance_shadow.v2` and the first v3 Platt
  mapping of that same raw M3 probability;
- fixed 0.5 and the prior training-rate constant remain global references.

The v3 Platt output is a benchmark only. It is never a feature, target,
pseudo-label, duplicated sample, or fitting weight. This prevents recursive
self-distillation and preserves real settlement as the sole supervised label.

The predeclared primary baseline is phase-specific: M2-Z for M2 rows and raw
M3-v2 for M3 rows. Alternative old models are reported as secondary matched
benchmarks and cannot be selected after seeing the holdout.

## Acceptance Gates

An M4 candidate is persisted only when all gates pass on the sealed holdout:

- Brier and Log Loss strictly improve over the primary matched baseline;
- ECE does not exceed the primary matched baseline;
- neither M2 nor M3 phase Brier regresses by more than 0.005;
- calibration intercept is in `[-0.1, 0.1]` and slope in `[0.8, 1.2]`;
- at least two sessions and two volatility regimes are represented;
- at least 50 high-confidence observations exist at the frozen 0.70 threshold;
- high-confidence wrong rate is no greater than 20%;
- event-weighted predictions and model parameters are finite and deterministic.

Passing creates only a research candidate. `actionable` is permanently false.
A separate reviewed future-OOS protocol is required before any runtime
integration.

## Isolation And Artifacts

Code ownership is a new `research::ten_minute_m4` module and a standalone
`ten-minute-m4` CLI. Existing `ten_minute_m2` public contracts remain unchanged.

Each fresh output directory may contain:

- `m4_source_snapshot/` with immutable copied inputs;
- `m4_dataset.json` with rows, event weights, exclusions, and provenance;
- `m4_training_report.json`, always written for a completed fit;
- `m4_reliability_bins.json` with overall, M2, and M3 bins;
- `m4_candidate.json`, written only when every gate passes.

The command rejects a non-empty output directory. It never writes to the input
logs or any existing M2/M3/v3 directory. No future-OOS state, launcher, runtime
display, or trading decision is created in this change.

## Failure Handling

Source mutation during snapshotting, conflicting duplicate events, conflicting
labels, cross-phase settlement mismatch, future features, identity mismatch,
non-finite features, or output reuse fail closed with no candidate. Ordinary
sample insufficiency or metric failure produces a rejected research report but
no model artifact.

Atomic durable JSON writes prevent partial reports. All artifacts bind source
hashes, feature schema, split boundaries, selected L2, model coefficients, and
protocol version into deterministic identities.

## Testing And Verification

Tests are written before implementation and cover:

- event weights summing to one;
- phase and interaction feature encoding;
- explicit momentum missingness;
- strict event-grouped chronological folds and embargoes;
- sealed holdout labels not affecting selected parameters;
- v3 appearing only in benchmark structures;
- matched overall and phase metric gates;
- accepted and rejected artifact isolation;
- source snapshot mutation and output collision failures;
- deterministic replay and model hashes;
- CLI wording: `研究专用 · 不可执行`.

Verification runs focused M4 tests, relevant M2/M3 regression tests, the real
data dry run in a new research directory, and the complete Rust suite. The real
data result is reported whether accepted or rejected; no threshold is weakened
to force a candidate.

