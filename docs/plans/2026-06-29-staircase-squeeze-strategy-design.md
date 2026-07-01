# Staircase Squeeze Strategy Design

## Goal

Quantify the repeated impulse-base-pullback pattern visible in BTC 1m candles and evaluate two independent 10-minute event-contract Alpha rules:

- `SSE-LONG-CONT`: trade continuation after a valid rising staircase pullback.
- `SSE-SHORT-BREAK`: trade the reversal after the rising staircase exhausts and breaks its last base.

## Shared Feature

`StaircaseSnapshot` is computed from recent closed futures 1m candles. It uses local swing pivots instead of fixed time chunks and exposes:

- readiness and phase (`None`, `Building`, `Continuation`, `Exhaustion`, `Breakdown`)
- rising push count
- first impulse low, latest peak, last base high/low
- total impulse bps and latest pullback retrace
- last-base duration
- peak distance from 1m Supertrend
- structural quality score

The long rule requires at least three rising pushes, rising swing lows, a controlled pullback that holds the last base, and 1m Supertrend support. The short rule requires a previously valid rising staircase, terminal extension, and a close below both the last base and Supertrend support.

## Research Boundary

Both rules start as `research`. They are registered as plugins but excluded from live and paper execution. A dedicated research test scans every closed 1m candle from the existing local cache, avoiding the old classifier grade and `0/3/5/8` scan-minute gates.

Reports keep long and short samples separate and include:

- fixed 10-minute directional settlement win rate
- `+0.8R before -1R` first-touch result
- sample count and expectancy
- first-half and second-half split

No liquidity/OI claim is made in the first K-line-only baseline. Those inputs can be added only after the structural Alpha proves stable.

