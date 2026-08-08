# Crowd Entry Readiness And Restart Recovery Design

## Problem

Crowd Entry currently gates all Monte Carlo work on the liquidity service's
composite `is_execution_grade` flag. That flag requires depth, aggTrade, and
bookTicker messages all to be younger than the global signal-latency limit.
During a quiet market, the last aggTrade can age past two seconds while the
order book remains ready and fresh. The terminal then incorrectly prints
`盘口不完整`, and the runtime returns before Monte Carlo input validation even
when its retained real-trade reservoir already exceeds every sample threshold.

A separate restart defect restores the probability lifecycle but not its
in-memory paired-review snapshot. The first material opposite episode after a
restart then fails with `conflict review has no before snapshot`.

## Decisions

### Crowd Entry market readiness

Introduce a Crowd Entry-specific market readiness boundary. Probability
research may proceed only when all of the following are true:

- the order book status is `Ready`;
- an order-book summary is present;
- the order-book age is within the configured order-book limit;
- the depth feed total latency is within the configured signal-latency limit;
- the API snapshot is within the Crowd Entry snapshot-age limit;
- the current price is finite and positive.

Do not require the last aggTrade or bookTicker message to be younger than two
seconds at this boundary. Real trade sufficiency, both aggressor sides, and
return residuals remain mandatory in `build_monte_carlo_input`. This removes a
duplicate low-activity veto without weakening the order-book safety gate.

### Restart snapshot rehydration

When Candidate, DataHold, or FormalFrozen state is restored, mark the paired
review snapshot as needing rehydration. The first ready probability input after
restart rebuilds the in-memory Monte Carlo input, path context, and observation,
then returns a no-op lifecycle update. It does not emit or evaluate an opposite
episode. All subsequent observations use the normal conflict-review logic.

## Scope

- Runtime/data-readiness handling only.
- No Monte Carlo formula, probability threshold, settlement, or Alpha rule
  changes.
- Terminal readiness wording continues to refer to the order book, now using
  the Crowd Entry-specific gate rather than the composite service grade.
- All edits land directly on `main` as requested.

## Verification

Use test-first regressions for a fresh order book with stale aggTrade composite
grade and for a restored candidate receiving immediate opposite evidence. Run
focused runtime tests, formatting, the complete test suite, and a release build.
