# Ten-minute M2/M3 Probability Rebuild Design

## Objective

Rebuild the M2 and M3 probability heads as isolated research candidates without replacing the
currently frozen `ten_minute_m2_future_oos_v3` generation. The rebuild must improve probability
quality, not merely produce more decisive directions or a higher in-sample AUC.

The output remains research-only and non-actionable. Existing CSV, JSON, model artifacts, and OOS
directories remain readable and unchanged.

## Root-cause evidence

The probability inference implementation is internally consistent: live and reconstructed rows use
the same ten-minute boundary, first causal anchor, exact settlement boundary, arithmetic distance in
basis points, and remaining-volatility normalization.

The active reconstructed M2 model has a materially steeper effective `z_remaining` slope than the
previous real-sample model (`1.145` versus `0.583`). On the first 58 post-rotation real events this
improves Brier and Log Loss, so a blanket rollback is not justified.

The active M3 head is structurally weaker. It maps raw `distance_to_strike_bps` through one global
logistic curve. Historical walk-forward calibration slopes differ sharply by volatility regime:

- low volatility: approximately `1.70`;
- medium volatility: approximately `0.92`;
- high volatility: approximately `0.61`.

This means the same raw distance cannot carry one stable probability meaning across volatility
states. Earlier M3 v3 and v3.1 post-hoc calibrators did not fix this: both worsened ECE and one was
explicitly rejected. The rebuild therefore changes the underlying probability features instead of
stacking another calibrator on the distance-only output.

## Candidate model

Create two phase-specific heads under a new isolated artifact schema:

\[
z_t = \frac{d_t}{\widehat{\sigma}_{0}\sqrt{r_t/600}}
\]

where `d_t` is the arithmetic distance from the fixed ten-minute strike in basis points,
`r_t` is the remaining number of seconds, and `sigma_0` is the causal M0 remaining-volatility
estimate frozen at the event anchor.

For each phase `h` in `{M2, M3}`, fit:

\[
\operatorname{logit} P_h(UP) =
\beta_{0,h} + \beta_{1,h} z_t +
\beta_{2,h} z_t \log(\widehat{\sigma}_{0}/\sigma_{ref})
\]

with `sigma_ref = 15 bps`. M2 and M3 never share coefficients. The interaction makes the probability
slope vary continuously with volatility and avoids discontinuities from hard low/medium/high bucket
switching.

Candidate acceptance requires the implied derivative with respect to distance to remain positive
through the frozen 5th-to-95th percentile volatility support. A larger positive distance must never
reduce `P(UP)`.

No momentum, order-book, OBI, calendar, or path features are added in this rebuild. Those belong to
separate challenger models and would make it impossible to identify whether the probability-scale
repair worked.

## Training protocol

Use the existing reconstructed Binance Vision dataset with its immutable source hash. Preserve event
blocks and chronological order.

1. Generate expanding-window out-of-fold predictions with a six-event embargo.
2. Select L2 regularization using only earlier folds.
3. Fit an optional positive-temperature Platt layer only from out-of-fold logits.
4. Compare identity and calibrated mappings on nested chronological validation; identity wins ties.
5. Evaluate the selected mapping on the untouched final chronological holdout.
6. Freeze final coefficients using data only through the artifact cutoff.

The current post-rotation real OOS cohort is a transfer audit only. It may reject a candidate but may
not tune coefficients, choose calibration methods, or alter thresholds.

## Acceptance gates

Each phase is accepted independently. M2 may remain unchanged while M3 advances, or vice versa.

- Holdout Brier and Log Loss must both be no worse than the current reconstructed phase head.
- At least one of Brier or Log Loss must improve by at least 1% relative.
- Overall holdout ECE must not exceed `0.05`.
- Every volatility stratum with at least 100 events must have ECE no greater than `0.08`.
- AUC may not fall by more than `0.01` absolute.
- High-confidence error rate at `P >= 0.70` or `P <= 0.30` may not increase.
- The monotonicity constraint must pass throughout frozen volatility support.
- The real post-rotation transfer cohort may not worsen both Brier and Log Loss.

Failure of any hard gate leaves the current phase model active. Historical improvement is never
sufficient to mark the artifact actionable; a fresh Future OOS generation remains mandatory.

## Isolation and compatibility

- Write candidates below a new `artifacts/research_runs/ten_minute_m2_m3_probability_rebuild_*`
  directory.
- Use a new model schema and protocol hash; do not mutate `ten-minute-m2-probability-model.v2`.
- Do not edit or overwrite `logs/ten_minute_m2_future_oos_v2` or `v3`.
- Add a comparison report containing current head, challenger head, historical holdout, volatility
  slices, real transfer audit, blockers, and per-phase acceptance.
- Keep `actionable=false` in every artifact and report.
- Model rotation, live recording, and startup-script changes are explicitly outside this design.

## Verification

- Rust/Python feature parity for `z_t` and the volatility interaction.
- Deterministic training for a fixed seed and source hash.
- Tests for chronological folds, embargo, no holdout tuning, monotonicity, independent phase
  acceptance, and atomic artifact persistence.
- Golden comparison against the currently frozen M2/M3 models on identical rows.
- Focused tests followed by workspace formatting, checking, and full test execution.

