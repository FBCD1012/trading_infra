# Crowd Entry Touch Flow Boundary Design

## Problem

Crowd Entry registers a formal signal and immediately observes the same liquidity snapshot. When the signal price is already inside the entry zone, the path engine emits `EntryZoneTouched`. The existing flow counter only accepts trades at or after the registration timestamp, while the snapshot's aggregate trades occurred before that timestamp. The first and only touch line therefore reports `0.00/0.00 BTC` even when the trade reservoir contains substantial flow.

## Considered approaches

1. **Recommended: separate pre-touch context from post-touch confirmation.** At touch time, report aggressive flow from the ten seconds ending at the touch observation. Record the touch timestamp, then start the direction-activation accumulator strictly after it. This preserves the causal boundary.
2. Delay the touch message until several seconds of post-touch trades arrive. This avoids zero values but hides the actual time of contact and makes path timestamps inaccurate.
3. Remove quantities from the touch message. This is semantically safe but discards useful context the operator explicitly wants.

## Approved behavior

- A price crossing or already residing in the entry zone emits the touch event immediately.
- The touch event labels its quantities explicitly as `触达前10s` and calculates them from valid unique trades in `[touch_time - 10s, touch_time]`.
- Pre-touch trades never enter the post-touch activation accumulator.
- Post-touch flow accepts only valid unique trades whose timestamp is strictly later than the recorded touch time.
- Direction activation remains a one-time path event and uses only post-touch flow.
- The change is isolated to Crowd Entry path observation and display. Signal probabilities, formal-signal release, Monte Carlo simulation, settlement timing, and other strategies do not change.

## Data flow

The runtime already maintains a 60-second deduplicated trade reservoir. Path observation will consume that reservoir instead of only the liquidity snapshot's two-second trade slice. The path display state computes the ten-second pre-touch context once, stores the touch timestamp, and independently accumulates subsequent trades for activation.

## Verification

- Reproduce an immediate same-snapshot touch with trades immediately before registration; the touch line must show their real quantities.
- Verify those pre-touch trades cannot activate the primary direction.
- Verify later post-touch trades can activate it once and duplicate snapshots cannot double-count them.
- Run focused Crowd Entry tests, process-level tests, formatting checks, and the full Rust test suite.
