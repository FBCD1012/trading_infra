# Crowd Entry Terminal Data Blocks Design

Date: 2026-08-02

## Objective

Replace terse Crowd Entry state lines with auditable Chinese research data blocks. The terminal must answer what the zone represents, which initiating side is stronger, what observable facts support that judgment, and when the fixed ten-minute contract settles.

This is a display and runtime-presentation change. It does not change zone planning, intent scoring, registration identity, frozen direction, path collection, or settlement rules.

## Direction Semantics

`LONG` means public market evidence currently supports aggressive buyer-led position initiation near the zone. The terminal labels it `疑似散户多单开仓区`.

`SHORT` means public market evidence currently supports aggressive seller-led position initiation near the zone. The terminal labels it `疑似散户空单开仓区`.

These labels describe aggregate behavior consistent with crowd entry. They must not claim that individual retail accounts were identified. Long and short scores remain deterministic evidence scores, not calibrated probabilities.

## Material Terminal Events

The foreground terminal prints full blocks only for material events:

1. readiness;
2. first registration of a zone in the current wall-clock ten-minute window;
3. the first observed reversal away from the frozen registration direction;
4. the first conflict observation for an unregistered zone;
5. data-quality pause and recovery transitions;
6. process exit.

Ordinary path score changes remain in runtime state and must not print another terminal event. A registered zone may report at most one reversal block during its ten-minute lifecycle. Returning to the frozen direction or oscillating again does not create additional terminal output or registration.

## Registration Data Block

A registration block contains:

- behavioral label: suspected crowd long-entry or short-entry zone;
- normalized zone bounds and current price;
- whether price is inside the zone and signed distance from the zone center in basis points;
- long and short evidence scores, explicitly labeled as scores;
- aggressive buy and sell acceleration;
- 60-second CVD and 60-second price displacement;
- OI change and OI age, or an explicit unavailable/stale label;
- 30-second bid and ask depth changes and depth-pressure state;
- merged zone sources;
- localized positive reason codes for the selected side;
- fixed wall-clock ten-minute target and remaining seconds;
- explicit statement that the direction is frozen and later observations update only the path.

Representative output:

```text
┌─ 疑似散户多单开仓区 ─────────────────────
│ 区域       63511.17–63574.71
│ 当前价格   63532.40 · 位于区域内 · 距中心 -1.6bps
│ 判断       激进买方开仓意图更强 · 多90 / 空20（证据分，非概率）
│ 订单流     买方加速 2.41x · 卖方加速 0.73x
│ CVD/价格   60秒CVD +18.60 BTC · 60秒位移 +3.20bps
│ OI         +0.024% · 数据年龄 4.2s
│ 盘口       买盘变化 +6.3% · 卖盘变化 -11.7% · 买方增强
│ 区域来源   区间高点 + 成交量价值区上沿 + 高成交量节点
│ 依据       进入区域 + 买方加速 + OI扩张 + 卖盘撤出
│ 结算       12:50:00 · 剩余327秒 · 固定十分钟
│ 状态       已登记 · 首次方向冻结 · 后续只记录路径
└────────────────────────────────────────
```

## Reversal And Conflict Blocks

A reversal block uses the same observable facts and clearly separates frozen direction from current evidence:

```text
┌─ 首次反向证据 ───────────────────────────
│ 区域       63511.17–63574.71
│ 冻结方向   疑似散户多单开仓
│ 当前证据   激进卖方开仓意图更强 · 多35 / 空75
│ 处理       只更新路径 · 不重复登记 · 结算时间不变
...
└────────────────────────────────────────
```

An unregistered conflict block prints both sides' evidence and states `方向不明 · 不登记`. It appears once per zone until the zone obtains a material registration state.

## Missing Data

Missing observations must be explicit rather than silently formatted as zero:

- missing OI: `不可用`;
- stale OI: `已过期 · 年龄 ...`;
- missing depth change: `不可用`;
- missing trade flow: registration remains blocked by existing scoring rules.

Pause output must identify the failing feed and measured age when those diagnostics are available. Correcting execution-grade semantics belongs to the liquidity engine and is not achieved by suppressing display lines.

## Architecture

`src/crowd_entry/display.rs` owns localized labels and pure formatting. It accepts a display snapshot assembled from existing `ForecastDraft`, `ZoneFeaturesV1`, and `IntentAssessment` values.

`src/crowd_entry/runtime.rs` decides when a material event is printed. It keeps terminal-only per-zone emission state separate from `ForecastBook`, so display policy cannot change registration or settlement behavior.

No terminal formatter writes CSV, updates a forecast, changes a score, or mutates settlement state.

## Testing

Focused tests must prove:

- long and short labels describe suspected crowd entry rather than price prediction;
- registration blocks include all required raw feature values, zone sources, reasons, and settlement timing;
- absent or stale OI is explicit;
- conflict prints one block rather than two directional rows;
- a registered zone emits at most one reversal block despite later score oscillation;
- ordinary path updates produce no terminal block;
- existing registration and fixed ten-minute settlement tests remain unchanged;
- process output contains no legacy one-line `direction=`, `state=`, or repeated `[翻转]` stream.

