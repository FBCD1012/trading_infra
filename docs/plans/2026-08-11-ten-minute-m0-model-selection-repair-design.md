# Ten-Minute M0 Model Selection Repair Design

## Problem

The first M0 implementation always fits one full GAM over every available
Internal feature and then fits Platt calibration on one chronological
calibration window. On the 2026-08-11 real-data dry run this means 195 encoded
coefficients from 703 training events. Although 603 expanding-window OOF
predictions are computed, they are not used for model selection or calibration.

The failure is reproducible and unstable:

- with 1,171 accepted M0 events, the Platt slope was 0.1095;
- after one additional accepted event, the slope fell to 0.0481;
- both candidates predicted DOWN for all 235 sealed OOS events;
- sealed OOS Brier and Log Loss were worse than both the constant and raw
  structural benchmarks.

This is a model-selection and calibration defect. It is not repaired by
forcing balanced directions or weakening validation gates.

## Goals

- Select between models of different complexity using strictly prior,
  expanding-window evidence.
- Fit calibration from expanding OOF predictions instead of one fragile
  calibration window.
- Prefer the simplest candidate when quality is materially tied.
- Reject every candidate when none beats both the constant and raw structural
  benchmarks on the chronological selection cohort.
- Preserve the sealed OOS and future OOS cohorts as validation-only data.
- Keep the feature research path completely separate from Paper and Live.

## Non-Goals

- Do not force the selected model to emit both UP and DOWN classifications.
- Do not tune against sealed OOS labels.
- Do not weaken the 240-event, 48-hour, multi-session, multi-volatility future
  OOS publication gates.
- Do not manufacture Poly samples from 15-minute or misaligned contracts.

## Candidate Ladder

Internal training evaluates three deterministic candidates:

1. `core_linear`: a small, fixed set of price, volatility, return, lead/lag,
   depth, and flow features; numeric terms are linear and retain missingness
   indicators.
2. `all_linear`: every eligible Internal feature, but no spline knots; this
   tests whether broader coverage helps without the 195-column GAM expansion.
3. `full_gam`: the existing complete spline model, retained as a challenger.

The constant prior and existing raw structural probability are benchmarks, not
eligible winners. A new M0 candidate must beat both.

Poly uses the same ladder only after exact-contract aligned Poly rows satisfy
all chronological sample minimums. Until then it remains unavailable.

## Chronological Data Flow

The existing 60/20/20 ordering remains:

1. Training 60%: generate expanding-window OOF raw logits for every candidate.
2. Training OOF: fit ridge Platt calibration from genuinely prior predictions.
3. Selection 20%: score the frozen candidate and calibration without refitting.
4. Choose the lowest-Brier candidate that also beats the constant and raw
   structural benchmarks on both Brier and Log Loss. Break near-ties by lower
   complexity.
5. Sealed OOS 20%: report only; never select, calibrate, or refit from it.
6. Future OOS: unchanged post-freeze 240-event publication validation.

The model `trained_through_ms` is the last training target, not the selection
window boundary. This preserves strict as-of inference for selection and sealed
OOS scoring.

## Stability And Failure Semantics

Each candidate is rejected before selection when:

- expanding OOF calibration is unavailable or has a non-positive slope;
- its selection Brier is not lower than 0.25, the selection constant benchmark,
  and raw structural Brier;
- its selection Log Loss is not lower than both benchmark Log Loss values;
- its calibration ranking or numerical values are invalid.

If no candidate survives, training returns a structured no-winner audit and
does not replace the configured Internal model artifact. The CLI prints every
candidate's family, encoded width, OOF size, calibration slope, Brier, Log Loss,
and rejection reasons. This is a successful research conclusion, not a model
promotion.

A candidate that wins selection may still fail sealed or future OOS. It remains
research-only, and the existing validation report must expose those blockers.

## Persistence And Compatibility

The frozen artifact records the selected candidate family and selection metrics
in its training summary. Model identity includes the family and selection
evidence. Loading remains fail-closed on schema, protocol, channel, as-of time,
and coefficient width.

No rejected candidate overwrites an existing configured artifact. Explicit
temporary paths remain available for dry-run diagnostics.

## Testing

- Unit tests prove candidate feature widths and deterministic ordering.
- A failing regression fixture reproduces the high-dimensional collapse and
  proves the compact candidate wins or all candidates are rejected.
- Tests prove OOF labels are strictly later than each fold's fit cutoff.
- Tests prove selection and sealed labels cannot change fitted coefficients or
  Platt parameters.
- Tests prove sealed labels can change reports but not candidate selection.
- CLI tests prove no-winner runs leave existing artifacts untouched and print
  auditable reasons.
- The latest real CSV is trained only into a temporary directory.
- Focused suites, `cargo fmt --check`, full `cargo test`, and release build are
  required before completion.

