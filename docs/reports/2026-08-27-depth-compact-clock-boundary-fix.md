# Depth compact clock-boundary correction

## Defect

The one-second compact depth accumulator bucketed rows using local observation
time only, then rejected a row whenever Binance `E` or `T` was beyond that
local second's close. A normal exchange-clock lead of about 20 ms therefore
discarded every price-level delta from updates received just before a second
boundary. The raw tape remained intact, but the compact Path Risk feature tape
developed avoidable gaps and emitted one warning per level.

## Correction

Rows are now bucketed by the latest factual timestamp carried by the record:
observation time, local receive time, exchange event time or transaction time.
No timestamp is rewritten, clamped or inferred. Rows with absent exchange
clocks retain the existing local-time behavior.

## Verification

- Added regression coverage for the observed 2991 ms local / 3013 ms exchange
  boundary case and for records without exchange clocks.
- Focused compact archive and runtime depth-delta tests pass.
- An isolated live dry-run produced 48 compact seconds in the new UTC hour
  without any `source timestamp exceeds bucket close` rejection.
- Wall V2 persistence remained healthy and the run was stopped through the
  normal drain path.

No model, probability, strategy decision or trading mode changed.
