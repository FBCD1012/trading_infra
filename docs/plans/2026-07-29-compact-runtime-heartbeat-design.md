# Compact Runtime Heartbeat Design

## Goal

Keep the one-minute runtime heartbeat visible while reducing the normal output to one readable terminal line. Preserve the K-line, current-price, and liquidity freshness ages on every heartbeat.

## Scope

This is a display-only change owned by `app/display.rs` and the runtime composition around it. It must not change Alpha decisions, market-state classification, data collection, settlement, CSV schemas, persistence, or heartbeat frequency.

## Healthy heartbeat

The normal line uses compact labels and keeps only operationally useful state:

```text
[保活] 19:23:17 | W3/10 | BTC 64507.1 | 背景 震荡50·中性 | 10m 扫流动性·中性 | Alpha — | 数据 OK | age K1.5s/P336ms/L336ms | Poly 换期
```

The fixed age order is `K/P/L`: K-line, current price, and liquidity/order book. Each value retains its own compact unit.

Remove repeated prose such as `策略运行中`, `实时Alpha`, `当前价=`, `K线背景=`, `背景偏向=`, and `Alpha数据=`. A healthy price source is also omitted.

## Conditional diagnostics

Append diagnostics only when they require attention:

- stale OI;
- unavailable or degraded price source;
- incomplete warmup;
- stale Alpha inputs or other data-health failures.

The heartbeat ages remain present even when healthy. Diagnostics supplement them rather than replace them.

## Related runtime lines

- Merge a simple Polymarket lifecycle state such as `等待换期` into the heartbeat as `Poly 换期`.
- Keep detailed Polymarket contract/quote output on its own `[Poly]` line.
- Keep crowding observations, Alpha hits, settlements, and errors on separate lines because they are events rather than heartbeat metadata.
- Continue printing a heartbeat once per minute.

## Styling

Retain the existing terminal color pipeline and add compact status tokens to it where useful. Do not make color the only carrier of health or error meaning.

## Verification

Focused tests must cover:

- the exact compact healthy structure;
- the always-present `K/P/L` ages;
- conditional stale OI, degraded price-source, warmup, and unhealthy-data details;
- compact simple Poly state versus detailed Poly output;
- the unchanged one-minute interval;
- absence of the removed verbose labels.

Run formatting checks and the full Rust test suite before completion.
