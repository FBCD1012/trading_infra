# Crowd Entry Contract V2 Design

## Goal

Repair the Crowd Entry strategy semantics and terminal display at their source:

- one fixed ten-minute event contract produces at most one frozen recommendation and one settlement;
- multiple zones are evidence and path observations, not independent trades;
- crowd opening direction and market response use independent evidence families;
- the terminal shows one contract card instead of one large block per zone.

This remains research-only and never opens orders.

## Confirmed Root Causes

### Zone lifecycle was incorrectly used as the recommendation lifecycle

The v1 runtime owns forecast state by `ZoneId`. Every eligible zone therefore registers, prints, and settles independently even when all zones share the same ten-minute target and event result. Live data produced 58 timely rows from only 23 contracts, including five contracts with both UP and DOWN recommendations.

### Crowd direction and outcome response reused the same evidence

The v1 crowd-intent score used price displacement, depth pressure, and liquidity withdrawal. Structural advice then used those same inputs again as market response. This couples the crowd classification to the follow/fade classification, amplifies the same facts twice, and explains why the observed sample produced no Fade advice.

### The display faithfully exposed the wrong ownership boundary

The terminal printed one complete recommendation block for every zone registration. Formatting alone cannot repair that; recommendation ownership must move from zone to contract.

## Selected Timing

Use immediate first-snapshot freeze with no artificial delay.

When the first eligible snapshot appears in a ten-minute wall-clock contract:

1. evaluate every candidate zone in that snapshot;
2. collect all eligible zones before mutating state;
3. select one deterministic primary zone;
4. create one contract forecast and one advice;
5. freeze both until the existing target boundary.

Later snapshots never replace or recalculate the frozen advice. They may only append resonance, conflict, reversal, and market-path observations.

This preserves the user's requirement that the first trigger is immediate and the ten-minute round never restarts.

## Evidence Separation

### Crowd intent v2

The price being inside a planned zone is an eligibility gate, not directional probability evidence.

Only these features determine suspected crowd side:

- aggressive buy/sell acceleration: 45 points;
- signed 60-second CVD: 35 points;
- fresh OI expansion aligned with signed CVD: 20 points.

The existing registration threshold of 70 remains meaningful:

- acceleration plus aligned CVD = 80, so missing OI does not suppress a valid event;
- OI raises evidence strength but cannot create a side by itself;
- price, depth, and withdrawal cannot alter the crowd side.

Create a new `crowd_entry_intensity.v2` assessment function and keep v1 intact for historical schema compatibility.

### Market response v2

Only response features decide whether the contract follows or fades the suspected crowd:

- 60-second price displacement: 50%;
- depth pressure: 30%;
- bid/ask withdrawal: 20%.

These inputs are not used by crowd intent v2. Therefore:

- long crowd + bullish response => Follow UP;
- long crowd + bearish response => Fade DOWN;
- short crowd + bearish response => Follow DOWN;
- short crowd + bullish response => Fade UP.

Crowd strength becomes `abs(long_score - short_score) / 100`. Data completeness still shrinks the uncalibrated probability toward 50%. The 20%-80% bounds and 43%-57% Observe band remain.

Create `crowd_entry_structural_advice.v2`; do not append v2 semantics to advice v1.

## Contract State Engine

Introduce a contract-owned state keyed by the fixed wall-clock `window_start_ms` and `target_ts_ms`.

The state contains:

- stable contract/forecast identity;
- first signal timestamp and entry price;
- fixed target timestamp;
- primary zone;
- all same-snapshot resonance zones;
- frozen crowd assessment;
- frozen structural advice;
- first later same-side resonance;
- first later opposite-side conflict/reversal;
- settlement state.

### Primary-zone selection

From all eligible zones in the first snapshot:

1. choose the smallest absolute distance from zone center;
2. break ties by stable zone ID/source order.

All other eligible zones from that snapshot are stored as resonance evidence. They do not receive forecast IDs or settlement tasks.

### Later observations

- New same-side zone: append a path row as `resonance`; do not print another card.
- Strong opposite-side evidence: append a path row as `conflict` or `reversal`; print at most one compact conflict line.
- Repeated raw matches: update path/extrema only; no duplicate row when identity and material state are unchanged.
- New ten-minute window: arm a new contract independently.

## V2 Data Isolation

The existing process may continue writing v1 files until explicitly restarted. The new binary uses new files in the same Crowd Entry output directory:

- `forecasts_v2.csv`: one contract-level forecast row per ten-minute contract;
- `advice_v2.csv`: one frozen recommendation/probability row per contract;
- `paths_v1.csv`: append-only zone/path observations tied to the contract ID;
- `settlements_v2.csv`: one crowd-intent/contract outcome row per contract;
- `advice_settlements_v2.csv`: one recommendation outcome and probability diagnostic per contract;
- `settlement_control_v2.sqlite3`: independent durable settlement state.

Old v1 files remain untouched and readable. No incompatible header is mixed into an existing file.

## Terminal Display

### Registration

Print exactly one card:

```text
┌─ BTC 十分钟合约 · 18:30–18:40 · 已冻结 ─────────
│ 散户开仓   多方 · 证据 80/0
│ 合约建议   UP · Follow
│ 结构概率   UP 71.0% / DOWN 29.0% · 未校准
│ 主区域     63102.00–63165.00 · 区间低点
│ 区域共振   3 个 · 区间低点 / 价值区上沿 / 窗口高点
│ 订单流     买方加速 2.10x · CVD +32.0 BTC · OI +0.04%
│ 市场响应   价格上移 · 卖盘撤出 · 深度混合
│ 状态       首次建议冻结 · 后续只记录路径
│ 结算       18:40:00
└──────────────────────────────────────────
```

Do not print raw internal state names or separate full blocks for resonance zones.

### Later material conflict

Print at most once:

```text
[路径冲突] 18:30–18:40 · 出现空方开仓证据 · 原建议 UP/71.0% 保持冻结
```

Same-side resonance is persisted but silent.

### Settlement

Print one concise line when delivery is acknowledged:

```text
[结算] 18:30–18:40 · 建议 UP · 实际 DOWN · 错误 -1R · 概率误差 0.5041
```

Observe and late results must be labeled explicitly rather than formatted as wins/losses.

## Failure And Restart Semantics

- Settlement registration remains durable before CSV/display delivery.
- The frozen contract advice is embedded in the settlement payload; restart never recomputes it.
- V2 recorders reload contract IDs and remain append-idempotent.
- A restarted process skips already registered v2 contracts but restores outstanding settlement tasks from the v2 SQLite database.
- Missing OI shrinks probability; it does not block or become zero.
- Feed-health gates remain unchanged.

## Testing

- Intent v2 tests prove price/depth/withdrawal cannot change crowd direction.
- Advice v2 tests prove all four Follow/Fade branches and Observe are reachable.
- Contract-state tests prove one registration per window, deterministic primary selection, same-snapshot resonance retention, later path-only updates, and next-window re-arming.
- Recorder tests prove v1 preservation, v2 headers, append idempotency, and path isolation.
- Settlement tests prove one task/result per contract and v2 restart recovery.
- Display tests snapshot the one-card registration, one conflict line, and one settlement line.
- Process test proves multiple zones create one forecast/advice/settlement task, only v2-owned files are created in a fresh directory, and first Ctrl-C exits.
- Full format, test, and release-build verification is required before integration.
