# Crowd Entry Settlement Display Design

## Goal

Make the Crowd Entry fixed-settlement card state the event-contract result directly. The primary conclusion must come only from the trigger price and the first Binance aggregate trade at or after the ten-minute target boundary.

## Display Contract

The fixed-settlement card will show:

- recommended direction;
- trigger and settlement prices;
- signed price change in USDT and basis points;
- actual UP, DOWN, or FLAT direction;
- explicit prediction result: hit, failed, or not evaluable;
- settlement lag and price protocol.

Path observations such as entry-zone touch, adverse-zone touch, reclaim, absorption, sweep, and direct movement are secondary research outputs. They will not appear in the primary fixed-settlement card and will not affect its result.

## Behavioral Scope

This is a display-only change. It does not change Monte Carlo probabilities, signal selection, contract timing, settlement price selection, persistence schemas, or research path calculations.

## Verification

Regression tests will prove that a DOWN recommendation followed by a higher settlement price is displayed as a failed prediction, including the exact price change and settlement protocol. Existing display tests and the full relevant module tests must continue to pass.
