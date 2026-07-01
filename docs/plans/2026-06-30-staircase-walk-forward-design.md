# Staircase Short Candidates Walk-Forward Design

## Scope

Validate only two previously discovered research candidates:

- `FirstBreak/Short` with counter-directional near-book depth change at or below the training-period 25th percentile.
- `SecondConfirmation/Short` without an additional microstructure threshold.

No additional K-line or microstructure factors may be searched in this phase.

## Validation Layout

- Calendar segments: April, May, and June 2026 are reported independently.
- Walk-forward A: fit the depth threshold on the first 30 days, evaluate the following 30 days.
- Walk-forward B: fit the depth threshold on the first 60 days, evaluate the final 29 days.

For each segment, report fixed 10-minute win rate and expectancy, `+0.8R before -1R` expectancy, samples, wins, losses, and timeouts.

## Acceptance

A candidate remains eligible for later paper registration only when:

- each validation period has at least 30 samples;
- fixed 10-minute win rate exceeds the 55.56% break-even rate in every validation period;
- chronological segments have consistent direction;
- first-touch expectancy is not materially negative.

This phase is research-only and must not modify `config.yaml`, the live registry, or the paper registry.
