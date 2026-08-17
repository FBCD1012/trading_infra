# Ten-Minute M3 v3.1 Calibration Challenger Design

## Goal

Build a second isolated calibration experiment that can repair the nonlinear
mid-probability defect observed in M3-v3 without overwriting M3-v2, the
accepted v3 Platt candidate, or either future-OOS ledger.

The v3.1 experiment answers one narrow question: can a causal calibrator lower
both proper scoring losses without worsening calibration error?

## Evidence Driving The Change

On 335 chronological OOF events, v3 Platt improved Brier and Log Loss but
worsened ten-bin ECE from `0.068376` to `0.084759`. The largest new error came
from calibrated predictions in the 50%-60% bin: mean prediction `52.66%`
against an observed UP rate of `62.28%`.

Identity shrinkage and restricted Platt variants did not repair this:

| Method | Brier | Log Loss | ECE |
|---|---:|---:|---:|
| Identity/raw | 0.212931 | 0.613747 | 0.068376 |
| Intercept only | 0.212056 | 0.612298 | 0.088713 |
| Slope only | 0.212658 | 0.613754 | 0.080211 |
| Platt | 0.210892 | 0.610104 | 0.084759 |

No convex blend between raw and Platt beat raw ECE. The next experiment must
change the calibration function family and selection protocol.

## Candidate Families

Every selection set includes Identity. A fitted method cannot be selected
merely because it exists.

### Identity

\[
p' = p.
\]

Identity is the fail-closed baseline and proves whether calibration adds value.

### Platt

\[
\operatorname{logit}(p') = a + b\operatorname{logit}(p), \qquad b>0.
\]

This preserves the current v3 family as a fair comparator.

### Beta Calibration

\[
\operatorname{logit}(p') = c + \alpha\log(p)-\beta\log(1-p),
\qquad \alpha,\beta\ge 0.
\]

Separate UP-tail and DOWN-tail terms can represent asymmetric distortion that
a single Platt slope cannot. Coefficients are regularized toward the identity
mapping `(c, alpha, beta)=(0,1,1)` and rejected if monotonicity or finiteness
fails.

### Shrunk Monotone Piecewise Calibration

Use fixed probability knots at `0, 0.2, 0.4, 0.6, 0.8, 1`. Each knot estimate
combines local outcomes with an identity-centered prior. Pool-adjacent-violators
enforces a nondecreasing curve, and linear interpolation produces predictions.
Candidate prior strengths are frozen in configuration and selected only inside
the nested training process. Empty or sparse regions shrink toward identity.

## Nested Chronological Selection

The outer expanding folds estimate the v3.1 challenger. For every outer fold:

1. Use only the outer training prefix.
2. Create expanding inner folds inside that prefix.
3. Produce inner OOF predictions for Identity, Platt, Beta, and each piecewise
   prior strength.
4. Reject a fitted candidate unless inner OOF Brier and Log Loss both improve
   over Identity and ECE is no worse than Identity.
5. Select the eligible method with lowest inner Log Loss, then Brier, then the
   simpler frozen method order.
6. Refit only the selected method on the complete outer training prefix.
7. Score the untouched outer validation block.

Current outer validation labels never select their own calibrator. A final
artifact method is selected by the same inner-OOF procedure over the complete
development cohort, then fit once through the frozen cutoff.

## Acceptance

A v3.1 artifact is written only when aggregate outer OOF evidence satisfies:

- Brier strictly lower than raw M3-v2;
- Log Loss strictly lower than raw M3-v2;
- ten-bin ECE no higher than raw M3-v2;
- finite probabilities strictly inside `(0,1)`;
- monotone mapping;
- at least two effective outer folds;
- selected fitted method beats Identity in enough outer selections to avoid a
  one-fold accident;
- permanent `actionable=false`.

If Identity wins final selection or any aggregate acceptance gate fails, write
the diagnostic report but no accepted artifact.

## Isolation And Artifact Contract

Use a new schema and filenames:

- `m3_calibration_v3_1_candidate.json`
- `m3_calibration_v3_1_training_report.json`

The artifact binds the v2 source identity, v2 model version, frozen cutoff,
selected method, fitted parameters/knots, nested-fold configuration, and
artifact hash. It does not modify or reuse the current v3 artifact path.

This iteration implements historical candidate selection only. It does not
start a second future ledger until real-data nested OOF passes every acceptance
gate. If accepted, future-OOS lifecycle work remains a separate explicitly
reviewed batch.

## Metrics And Diagnostics

The report includes, for raw and v3.1 outer OOF:

- Brier, Log Loss, AUC, ECE;
- calibration intercept and slope;
- high-confidence count and wrong rate;
- reliability-bin counts, mean prediction, actual rate, and ECE contribution;
- selected method per outer fold;
- inner candidate metrics and rejection reasons;
- aggregate blockers and non-actionability.

ECE remains a hard guard, not the numerical optimization target. Candidate
fitting optimizes regularized likelihood; selection requires proper-score gain
and prevents bin calibration deterioration.

## Non-Goals

- no M3 distance-feature refit;
- no session- or volatility-specific calibrator with the current sparse regime
  counts;
- no Alpha, Paper, Live, Crowd Entry, or Path-Shape integration;
- no overwrite of v2, v3, or their logs;
- no claim of validation from historical nested OOF.
