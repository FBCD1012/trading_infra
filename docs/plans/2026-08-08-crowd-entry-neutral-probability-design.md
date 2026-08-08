# Crowd Entry Neutral Probability Design

## Problem

The base Crowd Entry Monte Carlo estimate can legitimately produce equal
`p_crowd_long` and `p_crowd_short` counts. The runtime currently asks
`ContractCandidate::apply_probabilities` to choose a leading side before it can
build the path context. An exact tie returns `None`, is converted into the fatal
error `crowd probabilities have no leading direction`, and terminates the
entire realtime command.

## Decision

Treat an exact crowd-side tie as an unresolved observation at the runtime
registration gate. Do not invent a LONG or SHORT tie-breaker, do not build a
direction-dependent path simulation, and do not register a contract for that
observation. Return normally so the next market event can be evaluated.

Keep `ContractCandidate::apply_probabilities` strict because callers that use it
already promise to have a directional probability distribution. The runtime
must check `leading_direction` before calling it. This preserves the invariant
without making a normal neutral market state fatal.

## Scope

- Change only Crowd Entry runtime orchestration.
- Do not change Monte Carlo formulas, seeds, thresholds, lifecycle rules, or
  settlement behavior.
- Add a focused regression test proving a ready tied estimate is skipped rather
  than returned as an error.
- Keep terminal output quiet for each transient tie; persisted calibration and
  neutral-observation instrumentation are separate research work.

## Verification

Run the focused Crowd Entry runtime test, the Crowd Entry test set, formatting,
and the complete Rust test suite.
