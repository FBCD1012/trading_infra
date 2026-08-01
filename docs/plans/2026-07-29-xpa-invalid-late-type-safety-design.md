# XPA INVALID_LATE Type-Safety Design

## Problem

The legacy XPA-10M settlement path restores durable pending observations on
startup. When the first current AggTrade arrives long after a restored target,
the classifier sets `timely=false` but still derives an event outcome,
directional win/loss, and realized R. The CSV and terminal formatter then expose
those synthetic values. The kernel adapter shares the same classifier, so a
lane cutover alone would not correct the semantics.

## Decision

Make invalidity representable in `GuidanceSettlement` instead of relying on
every downstream consumer to remember the `timely` guard:

- timely settlements retain `Some(EventOutcome)`, `Some(up_win)`,
  `Some(guidance_win)`, and `Some(event_result_r)`;
- late settlements set all four fields to `None`;
- target time, actual time, lag, timeliness, and observed price remain available
  as audit evidence.

No existing CSV row is rewritten automatically.

## Output Semantics

For a late settlement:

- terminal notification reports `INVALID_LATE` and lag, with no WIN/LOSS or R;
- compatibility outcome is `INVALID_LATE`;
- CSV `outcome` is `INVALID_LATE`;
- CSV `up_win`, `guidance_win`, and `event_result_r` are empty;
- calibration/fair-history domain events remain absent;
- legacy, shadow, and kernel paths produce the same parsed values.

Timely WIN, LOSS, and FLAT behavior remains unchanged.

## Verification

Add a regression fixture matching the observed startup recovery: a 600-second
signal resolved roughly 4 hours 47 minutes late with a 5-second maximum lag.
Assert the type contains no result values, the terminal and compatibility
outcomes are `INVALID_LATE`, the three CSV result fields are empty, and no
history event is emitted. Keep focused coverage for timely outcomes, then run
formatting and the full test suite.
