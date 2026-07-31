# Ten-Minute Pricing Event Metrics Design

## Goal

Make the Binance ten-minute pricing report distinguish one strategy decision per
independent contract event from the M0/M3/M5/M8 probability path observations.
The report must stop presenting correlated path rows as independent trades.

This change affects research evaluation only. It does not change collection,
settlement, the structural probability formula, Paper eligibility, or Live
eligibility.

## Confirmed strategy semantics

Each ten-minute event has one immutable strategy entry:

1. Sort the event's samples by `sample_time_ms`.
2. Find the first sample whose UP or DOWN probability reaches the fixed
   break-even threshold.
3. Freeze that sample's direction and realized payoff as the event entry.
4. Treat every later M0/M3/M5/M8 sample as path evidence only.
5. If no sample reaches the threshold, the event has no strategy entry.

This is the same lifecycle principle used by the Alpha window state engine:
the first valid trigger owns the event, while later observations update the
recorded path without creating another strategy trigger.

## Report structure

`TenMinutePricingSegmentReport` will retain probability-calibration metrics over
all path observations:

- rows
- Brier score
- log loss
- ECE
- calibrated rows
- shadow-actionable rows

The existing row-level direction fields remain available for artifact
compatibility, but their names and terminal labels must explicitly identify
them as path-observation metrics.

The report will add primary event-entry metrics:

- `entry_events`
- `entry_wins`
- `entry_win_rate`
- `entry_expectancy_r`
- event-level bootstrap EV interval

Promotion decisions that depend on directional payoff, EV, confidence
intervals, or stability will use the frozen event-entry results rather than
path rows.

## Phase and baseline diagnostics

Each segment will contain diagnostics for M0, M3, M5, and M8. Every phase
diagnostic will report:

- total observations
- threshold-actionable observations
- actionable path wins and accuracy
- current-price-side baseline wins and accuracy

The current-price-side baseline answers whether the structural direction adds
anything beyond the sign of `entry_price - strike_price`. This is a diagnostic,
not a new strategy.

Phase is derived from event time:

`phase_minute = floor((sample_time_ms - window_start_ms) / 60_000)`

For current markouts, `window_start_ms` is derived as
`target_markout_ms - 600_000`. Only configured phases M0/M3/M5/M8 are reported.

## Rolling holdout disclosure

The current 70/30 chronological split is recalculated whenever the input grows,
so it is a rolling chronological holdout rather than a frozen future
validation set.

The report schema and terminal text will disclose this directly. Frozen model
validation remains owned by the existing candidate/fair-model validation state
engine and is not reimplemented here.

## Bootstrap correction

The current bootstrap uses the low bits of a linear congruential generator and
then applies `% sample_count`. For power-of-two event counts such as 8 or 16,
each resample repeats the same index cycle and produces a degenerate confidence
interval.

Replace index generation with a deterministic SplitMix64-style generator and
map its mixed 64-bit output to the sample range using multiply-high reduction.
The result remains reproducible while avoiding the observed power-of-two
degeneracy.

## Terminal output

The formatted report will lead with the event-entry result:

- `entries=<wins>/<events>`
- `entry_win=<rate>`
- `entry_EV=<value>`
- `entry_CI=[low,high]`

It will separately label:

- `path_obs=<wins>/<actionable_rows>`
- `path_acc=<rate>`

The word `trades` will not be used for path observations.

## Compatibility

- Existing CSV schemas remain unchanged.
- Existing raw data remains readable.
- Existing report JSON fields remain present where practical.
- The report schema version increments because consumers gain new fields and
  the primary strategy-performance meaning changes.
- No automatic Paper or Live promotion is enabled.

## Tests

Focused tests will prove:

1. Multiple correct path rows in one event count as one entry win.
2. A later direction reversal does not replace the first entry.
3. Events without a threshold-crossing sample produce no entry.
4. Phase diagnostics separate M0/M3/M5/M8.
5. The current-price-side baseline is reported independently.
6. Bootstrap intervals do not collapse for heterogeneous 8- and 16-event
   inputs.
7. Formatted output labels entries and path observations separately and never
   labels path rows as trades.
8. Existing chronological event grouping, loader validation, and promotion
   blockers remain intact.

