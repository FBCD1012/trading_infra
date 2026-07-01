# Stable Crowding Display Design

## Goal

Keep retail crowding and estimated liquidation calculations realtime while making terminal output concise, stable, and explicit about sudden invalidation.

## Problem

The runtime currently has two independent event emitters for the liquidation map and retail crowding. A 10-second throttle limits each emitter, but score changes, price-zone movement, and near-balanced dominance flips can still generate repeated multi-line output. The displayed `High` confidence describes source-data quality, not persistence of the inferred market state.

## Design

- Continue calculating on every liquidity event.
- Combine liquidation-map and retail-crowding information into one compact observation line.
- Promote a directional observation only after the same side remains dominant for 20 seconds and its score lead is at least 12 points.
- Do not emit ordinary score or amount fluctuations.
- Emit only when a stable dominant side changes, a selected entry/liquidation zone crosses a $50 bucket, or the state becomes invalid.
- Detect an abrupt price move of at least 35 bps from the candidate baseline. Invalidate the displayed observation immediately and print a single `瞬时冲击，原状态暂停参考` line. A new direction must pass the full persistence rule again.
- Heartbeat shows one compact crowding line and does not repeat a separate liquidation-map line.
- Observation state remains display-only. It does not enter Alpha scoring, liquidity confirmation, paper registration, or execution.

## Compact Output

```text
[拥挤] 09:49 | 空73 > 多60 | 空入≈59450 | 上清≈62200 | 稳定24s
[拥挤] 09:50 | 瞬时冲击，原状态暂停参考
```

## Testing

- Candidate does not emit before 20 seconds.
- Stable state emits once after 20 seconds.
- Ordinary score changes do not re-emit.
- A $50 bucket change emits once.
- A dominance flip must persist for 20 seconds before emission.
- A 35 bps shock invalidates immediately and only once.
- Alpha decision output behavior remains unchanged.
