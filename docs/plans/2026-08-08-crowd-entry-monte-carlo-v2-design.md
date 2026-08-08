# Crowd Entry Monte Carlo v2 Design

## Goal

Replace the unit-inconsistent Crowd Entry terminal-price simulation with a time-scaled v2 research protocol while preserving v1 historical rows and all existing lifecycle, freeze, and settlement gates.

## Evidence

- In the latest 200 candidate observations, 88% of `p_up` values were within two percentage points of 50%.
- In 155 observations where the simulated crowd side exceeded 95%, 85.8% still had `p_up` within two percentage points of 50%.
- Timely settlements showed a median absolute ten-minute move of 4.68 bps, while the current tick-residual simulation implied a median scale near 0.22 bps.
- The 20 timely v1 settlements had Brier score 0.3104 versus 0.2500 for a constant 50% forecast. This is a small research sample, but it is enough to reject execution use of the current output.

## Chosen Approach

Introduce `crowd_entry_order_flow_mc.v2` in place for new simulations. Keep v1 CSV/JSON rows readable and never rewrite them. A direct v1 overwrite would destroy protocol comparability; a calibration-only patch would hide the incorrect dynamics instead of fixing them.

## Simulation Design

### Time-scaled residuals

Aggregate recent trades into non-overlapping five-second price buckets. Calculate one log return per completed five-second interval, then center those interval returns before resampling. The simulation step remains five seconds, so one sampled residual and one simulated step use the same unit.

Require at least six usable five-second returns, representing about thirty seconds of time coverage. The existing twenty-trade minimum remains necessary for empirical buy/sell marks but no longer substitutes for time coverage. This threshold is deliberately separate because a roughly sixty-second reservoir cannot contain twenty non-overlapping five-second returns.

### Signed price response

Define flow imbalance as `(buy_60s - sell_60s) / (buy_60s + sell_60s)`. Compare its sign with the signed 60-second price return:

- aligned response: flow and price move in the same direction;
- opposed response: price moves against dominant flow;
- weak response: price barely moves despite material imbalance.

Absorption is high for weak or opposed response and low for aligned response. Opposed response must never be treated as strong same-direction transmission merely because its absolute price move is large.

### Permanent and transient impact

Each step produces signed order-flow pressure. Split its price effect into:

- a permanent component accumulated into log price;
- a transient component retained in an impact state and allowed to decay.

Absorption reduces the permanent share. Resilience controls transient decay. This allows persistent directional flow to affect the ten-minute terminal price without treating every visible-depth interaction as fully permanent.

### Stable comparisons

Derive simulation randomness from the lifecycle episode rather than each rolling observation identity. Adjacent observations in one candidate episode should use common random numbers so probability changes reflect changed inputs rather than a new random draw. Independent formal contracts remain independently seeded.

## Compatibility

- Set `MONTE_CARLO_VERSION` to `crowd_entry_order_flow_mc.v2` for new rows.
- Preserve the existing schemas and v1 deserialization.
- Do not rewrite or delete v1 logs.
- Do not change lifecycle thresholds, formal freeze criteria, contract horizon, settlement price protocol, or CLI heartbeat cadence.
- Continue labelling output as uncalibrated research probability until out-of-sample calibration evidence exists.

## Verification

Focused tests must prove:

1. Per-trade residuals are aggregated into five-second returns before simulation.
2. Opposed price response produces more absorption than an equally large aligned response.
3. Persistent buy pressure raises terminal `p_up`, and persistent sell pressure lowers it.
4. Adjacent observations in the same lifecycle episode can share a seed.
5. v1 persisted estimates still deserialize while new estimates carry the v2 version.
6. Existing freeze, settlement, and display tests remain unchanged and pass.

After focused tests, run formatting, the complete library test suite with local loopback permission, and a release build.
