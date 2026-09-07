# BTC Options Current Structure Dashboard Design

## Goal

Replace the ten-minute-oriented terminal output with a stable current options-structure dashboard. The screen reports the current BTC price, the strongest strike-level OI and gamma concentrations with their quantities, and an auditable directional structure conclusion. It remains research-only and emits no trade instruction or calibrated probability.

## Display

An interactive terminal renders one fixed-height panel in place:

1. BTC underlying price, usable contracts, quote freshness.
2. Strongest total-OI strike, total/Call/Put OI and distance from spot in BPS.
3. Strongest gamma-OI strike, gamma-times-OI exposure and distance from spot in BPS.
4. Put/Call OI ratio, Put/Call volume ratio and 25-delta skew.
5. Structural conclusion and the exact evidence reasons.
6. REST/WebSocket/persistence health plus a summarized count of ignored historical Block rows.

The dashboard does not display ten-minute probability bands or a rolling ten-minute large-trade window. Redirected/non-interactive output remains line-oriented and contains no ANSI cursor controls.

## Structural conclusion

The conclusion is a deterministic interpretation, not a forecast probability:

- `偏看跌`: at least two available directional facts are bearish and none is bullish.
- `偏看涨`: at least two available directional facts are bullish and none is bearish.
- `证据冲突`: at least one bullish and one bearish fact are present.
- `中性`: available facts do not reach either directional quorum.
- `数据不足`: fewer than two directional facts are available.

Directional facts are:

- Put/Call OI ratio: bearish above `1.20`, bullish below `1 / 1.20`, otherwise neutral.
- Put/Call volume ratio: the same thresholds.
- 25-delta skew, defined as put IV minus call IV: bearish above `+2.0` vol points, bullish below `-2.0`, otherwise neutral.

Strike concentration location is displayed as market structure but is not used as a bullish/bearish vote. OI does not reveal whether positions are long or short, and gamma-OI concentration is a potential pin/hedging zone rather than a directional fact.

## Historical Block handling

The REST Block endpoint may replay expired contracts absent from the current exchange catalogue. These rows are not allowed to create current structure or directional evidence. They remain ignored, but the collector reports one aggregate count per refresh instead of one warning per row. Current-window zero values are labelled as `本次刷新新增=0`, so zero is not confused with a historical completed window.

## Safety and compatibility

- Existing persisted V1 portraits, quotes, trades and large-trade windows remain readable and unchanged.
- No model artifact, calibration gate, runtime strategy or trade path changes.
- The display calculation is pure and tested separately from REST, WebSocket and persistence.
- Missing or stale inputs produce `数据不足`; they never silently become zero evidence.

