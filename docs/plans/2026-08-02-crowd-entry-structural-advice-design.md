# Crowd Entry Structural Advice Design

## Goal

Add a research-only recommendation and structural UP/DOWN probability to the isolated `crowd-entry-forecast` command. The calculation must use the first registered crowd-entry zone, remain fixed until the current ten-minute event-contract boundary, and never affect Alpha, live, paper, or other probability pipelines.

This component is a deterministic structural estimator, not a fitted or calibrated model.

## Isolation Contract

- Keep ownership under `src/crowd_entry/*`.
- Do not register an `AlphaRule` and do not call existing Alpha or cross-market probability models.
- Do not open orders and do not change `allow_paper` or `allow_live` behavior.
- Reuse only the Crowd Entry feature snapshot, forecast lifecycle, and settlement kernel.
- Preserve the existing `forecasts_v1.csv` and `settlements_v1.csv` schemas.
- Add `advice_v1.csv` for frozen recommendations and `advice_settlements_v1.csv` for their outcomes.
- Continue using the Crowd Entry-owned SQLite database and process. Do not start, stop, or signal any other service.

## First-Registration Calculation

The estimator runs only when `ForecastBookUpdate::Registered` is emitted. Path updates, conflicts, and later reversals do not recalculate or replace the recommendation.

### Crowd-side strength

The common 20-point `price_inside_zone` contribution is nondirectional and must not become probability evidence.

```text
long_directional  = max(long_score  - 20, 0)
short_directional = max(short_score - 20, 0)
crowd_strength    = clamp(abs(long_directional - short_directional) / 80, 0, 1)
```

The registered forecast direction remains the suspected crowd side. `crowd_strength` measures separation between the two evidence scores; it is not displayed as a win probability.

### Market response

The response axis is expressed in UP coordinates and uses the thresholds already owned by Crowd Entry intensity scoring:

- Price response: `+1` at or above `+1 bp`, `-1` at or below `-1 bp`, otherwise `0`.
- Depth pressure: buy strengthening `+1`, sell strengthening `-1`, mixed/unavailable `0`.
- Withdrawal response: ask withdrawal of at least 5% is `+1`; bid withdrawal of at least 5% is `-1`; both or neither is `0`.

```text
response = 0.50 * price_response
         + 0.30 * depth_pressure_response
         + 0.20 * withdrawal_response
```

This deliberately distinguishes crowd direction from price outcome. A long crowd with negative response becomes a DOWN fade recommendation; a short crowd with positive response becomes an UP fade recommendation.

### Data quality shrinkage

Trade flow and current price are already mandatory registration gates. Optional data only controls shrinkage:

```text
quality = 0.70
        + 0.20 when usable depth pressure and bid/ask changes are present
        + 0.10 when OI is present and fresh
```

Missing OI is neutral and never interpreted as zero or as a direction. It only pulls the result toward 50%.

### Structural probability

```text
directional_strength = crowd_strength * response * quality
structural_up_probability = clamp(0.50 + 0.30 * directional_strength, 0.20, 0.80)
structural_down_probability = 1.0 - structural_up_probability
```

The hard 20%-80% range prevents an uncalibrated rule from emitting false 95%-99% certainty.

Recommendation direction is UP above 50% and DOWN below 50%. If the result is within 43%-57%, action is `OBSERVE`. Outside that neutral band:

- Outcome direction equals crowd direction: `FOLLOW_UP` or `FOLLOW_DOWN`.
- Outcome direction opposes crowd direction: `FADE_UP` or `FADE_DOWN`.

## Frozen Data Structure

Create a versioned immutable advice value containing:

- estimator version;
- forecast and zone identity;
- signal and fixed target timestamps;
- crowd direction and crowd strength;
- price, depth, and withdrawal response components;
- data quality;
- structural UP/DOWN probabilities;
- action and recommended event-contract direction;
- `calibrated = false`;
- reason and missing-data codes.

It is constructed once and cloned into display, advice registration persistence, and settlement payload. Runtime display code must not calculate strategy decisions.

## Persistence

### `advice_v1.csv`

Append one idempotent row per `forecast_id` at first registration. Include all frozen inputs and outputs required to reproduce the formula. Existing forecast files remain untouched.

### `advice_settlements_v1.csv`

At the existing fixed ten-minute settlement boundary, append one idempotent row containing:

- frozen advice version, action, direction, and probabilities;
- entry and settlement prices;
- actual UP/DOWN/FLAT event result;
- whether the directional advice was correct;
- squared probability error for the UP event when the settlement is timely;
- settlement timing and price protocol.

Late settlements remain invalid and do not produce correctness or squared-error values.

The existing `settlements_v1.csv` continues recording crowd-intent follow/fade observations with its current header.

## Terminal Output

Only the first registration block adds:

```text
│ 研究建议   UP · 跟随散户买方订单流
│ 结构概率   UP 71.9% / DOWN 28.1%
│ 概率性质   当前区域结构测算 · 未经过历史校准
│ 触发依据   价格上移 + 买方深度增强 + 卖盘撤出
│ 数据折扣   OI不可用 · 概率已向50%收缩
```

Reversal/path output continues to show the frozen crowd direction and must state that the recommendation and probability remain frozen. It does not print a second recommendation.

## Compatibility And Recovery

- Settlement payload accepts legacy records without advice; those records continue to settle into the existing settlement CSV and simply do not create an advice-settlement row.
- New payloads carry the frozen advice so restart recovery does not recompute it.
- Both advice CSV recorders reload delivered IDs and remain append-idempotent.
- Any schema mismatch rotates the incompatible file using the existing CSV policy rather than mixing headers.

## Verification

- Pure estimator tests cover follow long, follow short, fade long, fade short, observe, missing OI shrinkage, unavailable depth, bounds, and exact example arithmetic.
- Runtime/display tests prove advice is printed once and path reversals do not recompute it.
- Recorder tests prove headers, append behavior, restart idempotency, and path isolation.
- Settlement tests prove fixed ten-minute evaluation, correctness, squared error, late invalidation, and legacy payload compatibility.
- Process test proves the standalone command creates only Crowd Entry-owned files and exits on the first SIGINT.
- Finish with format checking, focused tests, full tests, and a release build.
