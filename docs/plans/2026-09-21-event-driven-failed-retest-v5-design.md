# Event-Driven Failed-Retest V5 Design

## Decision

Replace the V4 sidecar's fixed-phase, old-candidate-gated seed with a continuous event-driven shock seed. Keep the V3 120/180-second candidate evaluation unchanged as a separate experiment.

## Seed contract

Evaluate only when the aggregate-trade frontier advances. Use the latest causal five-second trade interval and select the attacking side from the sign of the interval price displacement. A seed is eligible when that side:

- has positive aligned price displacement;
- reaches the frozen minimum aggressive quote;
- reaches the frozen minimum aggressive-trade count.

The seed does not require the old candidate's pressure-share, pressure-acceleration, or aligned-response-change predicates. Those observations remain in the V3 ledger and can be joined by event time during later analysis.

Only one V5 episode may be active at a time. After a seed, a five-second cooldown prevents overlapping rolling windows from representing the same shock as multiple episodes. All later states continue through the existing causal state machine: initial shock, absorption candidate, reclaim, retest, failed retest, breakthrough, or expiry.

## Protocol and persistence

Use `shock_candidate_future_oos.v5` with seed protocol `failed_retest_event_seed.v1`. Write to a new V5 output directory so V4 identity and ledgers remain immutable. Episode, checkpoint, and settlement rows retain their existing shapes; the top-level identity records the new seed protocol.

## Display and authority

The third progress line continues to use independently settled episodes for the progress bar and additionally shows the cumulative number of event-driven shock seeds. Outputs remain uncalibrated, research-only, non-actionable, and no-trade.
