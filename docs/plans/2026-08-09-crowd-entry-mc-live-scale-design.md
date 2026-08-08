# Crowd Entry Monte Carlo Live-Scale Direction Design

## Problem

Crowd Entry Monte Carlo v2 receives healthy live data but frequently converges to
approximately 50/50. The stochastic return sample is centered, while simulated
order-flow pressure is divided by the full visible book and then mostly decayed.
At live Binance depth scales, the directional component becomes several orders of
magnitude smaller than the residual noise. Existing tests use unrealistically thin
books and do not expose this failure.

## Design

Keep the simulator signal-relative and keep stochastic residuals centered. Restore
direction through two separately auditable inputs:

1. Use the nearest monitored depth band (normally 5 bps) as executable depth. Fall
   back to the full order-book summary only when the band is absent or invalid.
2. Add a bounded recent-price drift parameter derived from the observed 60-second
   price response. Apply it with exponential decay, so one minute of observed
   momentum is not projected unchanged through the full ten-minute horizon.

The order-flow impact, price drift, and centered residual noise remain separate.
The parameter snapshot records the drift for later calibration. Because this
changes probability semantics, the simulator protocol advances from v2 to v3;
older snapshots remain readable through serde defaults.

## Safety Boundaries

- This remains research-only and does not enable paper or live trading.
- Missing price change produces zero drift rather than an invented direction.
- Balanced flow and flat price response remain approximately neutral.
- Drift is capped and decays; it cannot grow linearly for all 600 seconds.
- Data-quality gates remain unchanged.
- The live runtime is not coupled to any new service or dependency.

## Validation

- A runtime unit test verifies that a valid 5 bps band is preferred over full-book
  quantity.
- Live-scale simulator tests use 1,500-4,000 BTC full depth and realistic near-band
  depth to verify aligned buy/sell regimes move terminal probability materially.
- A neutral live-scale case must remain close to 50/50.
- A zero-price-response case must not receive directional drift.
- Focused Crowd Entry tests, formatting, and the complete Rust test suite must pass.

