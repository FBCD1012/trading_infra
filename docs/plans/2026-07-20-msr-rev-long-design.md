# MSR-REV-LONG Design

## Goal

Turn the strongest current microstructure reversal candidate into a named Alpha rule that is observable in realtime research and eligible for ten-minute paper settlement, while remaining ineligible for Live.

## Rule

`MSR-REV-LONG` matches only when all of the following realtime facts are present:

- flow state is `EffectiveImpulse`
- CVD trend is `Down`
- depth pressure is `Mixed`
- the 10-minute volume profile position is `BelowValueArea`
- absolute 60-second price change is at least 5 bps (`High` research bucket)
- liquidity data confidence is `High`
- the snapshot is execution grade
- maximum feed latency is at most 500 ms (`Fast` research bucket)

The action is Long, reversing the observed sell CVD, with a fixed 600-second paper settlement horizon. The initial metadata remains the observed estimate: win rate `0.635`, event payoff `+0.8/-1`, and expectancy `+0.143R`.

## Architecture

Extend `RealtimeMicrostructureSnapshot` with the already-computed flow, VP, volatility, quality, and latency facts. The liquidity adapter owns populating those facts; the Alpha rule only consumes them. Register the rule through `AlphaRuleId` and `AlphaRegistry`, then list it under `alpha.paper` in `config.yaml`.

The generic liquidity confirmer normally treats CVD opposite to an Alpha as a blocker. `MSR-REV-LONG` is explicitly a reversal rule, so its confirmation branch instead requires `CVD Down + Depth Mixed`; all ordinary confidence, execution-grade, freshness, VP, and paper registration gates stay active.

## Safety

- The rule is absent from `alpha.live`.
- Missing or stale context produces an unmatched candidate.
- `LateChaseRisk` and `ExhaustedContinuation` cannot match because the rule requires exactly `EffectiveImpulse`.
- Paper registration permits this named research candidate despite its honest C-grade prior; this exception does not weaken the A/S gate for other rules.
- Existing ten-minute pending persistence and settlement CSV remain unchanged.

## Tests

- Parse and register the new rule ID.
- Match the complete candidate and preserve `0.635/+0.143R/10m` metadata.
- Reject wrong flow state, VP, depth, volatility, stale latency, and non-execution-grade data.
- Confirm reversal liquidity without treating down CVD as a long blocker.
- Verify configuration places the rule in Paper and never Live.
- Verify the paper grade gate exception is limited to `MSR-REV-LONG`.
