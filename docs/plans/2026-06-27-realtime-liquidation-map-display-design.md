# Realtime Liquidation Map Display Design

## Goal

Continuously calculate the estimated future liquidation map from each realtime liquidity snapshot, cache the latest result, bind the same snapshot to Alpha conclusions, and expose a concise summary without flooding the terminal.

## Architecture

- `app/liquidation_map.rs` remains the runtime adapter around the pure estimator.
- `App` owns the latest estimated map and the last displayed map state.
- Every accepted liquidity snapshot refreshes the cached map using the latest feature snapshot, OI, funding, CVD, depth pressure, and volume-profile anchors.
- Alpha conclusions continue to carry their own snapshot-bound map.
- Heartbeat reads the cache and prints the latest strongest lower-long and upper-short bands.
- A change notification is emitted at most once every five seconds and only when the dominant band moves by at least 20bps, or its estimated amount/strength changes by at least 20%.

## Boundaries

- This remains an observation layer. It does not alter Alpha matching, grading, liquidity confirmation, or paper registration.
- Missing/stale OI produces an unavailable or lower-confidence map rather than fabricated values.
- Terminal output stays compact; the full band array remains in structured snapshots and paper JSON.

## Verification

- Pure change-detection tests.
- Runtime cache refresh tests.
- Heartbeat and conclusion formatting tests.
- `cargo fmt --check && cargo test`.
