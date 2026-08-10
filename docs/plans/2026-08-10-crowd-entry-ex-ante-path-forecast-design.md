# Crowd Entry Ex-Ante Path Forecast Design

## Goal

At the initial Crowd Entry observation, forecast the complete fixed ten-minute
settlement path using only information available at that observation. The
simulator must represent possible future cancellation, refill, rapid execution,
liquidity sweep, reclaim, and continuation events inside each simulated path;
it must not wait for later live observations before changing the forecast.

## Decision semantics

- `T0`, the opening price, and the fixed settlement timestamp are established
  once when the forecast is created.
- Every simulated path starts from the same T0 market state and evolves through
  the full remaining 600-second horizon.
- UP and DOWN are terminal settlement relations, not advice labels.
- The formal direction is the terminal relation with the larger unconditional
  probability across all valid paths.
- Conditional mechanism probabilities are explanations only. They must never be
  compared directly with unconditional terminal probabilities.
- The separate threshold-based `人工建议` must not override or duplicate the
  terminal direction. The display should report the formal direction and its
  probability source directly.

For example:

```text
P(UP) = P(UP, direct)
      + P(UP, absorption reversal)
      + P(UP, sweep reclaim)
      + P(UP, other valid terminal mechanisms)
```

The same mutually exclusive aggregation applies to DOWN. The UP, DOWN, FLAT,
and unresolved terminal masses must reconcile with the complete path count.

## Ex-ante event-path simulation

The simulator consumes the T0 price, trade-flow reservoir, structural zones,
depth behavior, data quality, and the accepted historical joint-path artifact.
It evolves a path through time-indexed market states such as:

```text
initial flow
  -> continuation | liquidity withdrawal | opposing refill
  -> adverse-zone sweep | no sweep
  -> reclaim | no reclaim
  -> terminal UP | DOWN | FLAT | unresolved
```

Cancellation, refill, execution, and price movement must be sampled jointly
from historically contiguous state transitions. They must not be invented as
independent post-processing bonuses or hand-tuned probability shifts. Suspected
spoof liquidity and rapid execution are T0 conditioning features that select or
weight plausible historical transitions.

No observation after T0 may enter that forecast. Later market data is used only
for settlement, path-audit comparison, and out-of-sample validation.

## Path tracker correction

Touching the adverse zone and reclaiming the entry zone are distinct ordered
events. A segment that first reaches the adverse zone cannot also prove reclaim
on the same observation. Reclaim requires a later path step whose endpoint
returns to the directionally correct side of the entry-zone boundary.

The Monte Carlo tracker and the live path-audit tracker must share these ordered
semantics so simulated mechanisms and actual-settlement labels remain
comparable. Adjacent or slightly overlapping zones must not collapse the two
events into one.

## Runtime and display

- Keep the one-time formal forecast and fixed settlement lifecycle.
- Do not introduce post-T0 live probability revisions for this feature.
- Replace ambiguous conditional-only labels with both denominators, for example:
  `反向扫后收回：总体28.3% · 占反向路径67.1%`.
- Display one formal direction derived from unconditional terminal probability.
- Preserve research-only and calibration-state warnings.
- Record the joint terminal/mechanism probability table and deterministic seed
  so every forecast can be reproduced.

## Validation and release gates

1. A regression test must prove that first adverse touch without a later return
   remains `sweep_no_reclaim`.
2. A regression test must prove that a later directional return is classified as
   `sweep_reclaim`.
3. Joint outcome probabilities must be mutually exclusive and sum to the valid
   path mass.
4. A terminal direction test must prove that advice selection cannot discard a
   large opposite mechanism branch or use a conditional percentage as a global
   probability.
5. A causality test must poison every post-T0 input and prove the original T0
   forecast is unchanged.
6. Deterministic seeds must reproduce path counts and terminal probabilities.
7. Focused Crowd Entry tests, formatting, and the full Rust test suite must pass.
8. Probability output remains research-only until purged walk-forward OOS Brier
   and Log Loss beat the declared baselines across multiple sessions and
   volatility regimes.

## Scope

This change corrects path ordering, probability aggregation, formal decision
semantics, and their display. It does not activate live trading, weaken data
quality gates, accept a rejected v6 artifact, or claim calibration quality that
has not passed the existing OOS release gates.
