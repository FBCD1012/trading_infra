# Trading Signal Terminal Emphasis Design

## Goal

Make actionable and near-actionable trading signals visually distinct from routine heartbeat,
market context, and research output without changing strategy decisions or execution behavior.

## Signal Hierarchy

- Candidate signal: yellow, headed by `[候选信号]`, with strategy, direction, expectancy,
  confidence/score, execution state, and the primary blocker.
- Executable long: bold green, headed by `[执行做多]`, with entry zone, stop, target, hold,
  expectancy, liquidity confirmation, and data freshness.
- Executable short: bold red, headed by `[执行做空]`, with the same fields.
- XPA research guidance: yellow candidate treatment only when it has a direction and positive
  edge. `Calibrating` and `NoTrade` remain compact research status lines.
- Settlement: green for `WIN`, red for `LOSS`, and yellow for non-executed observation results.
- Heartbeats: remain compact and no longer visually emphasize `Alpha=未命中`.

## Format

Signals use a stable ASCII panel so redirected logs remain readable without ANSI color:

```text
+-- [候选信号] --------------------------------------+
| 策略=R2S-ST-FAR | 方向=偏空 | 执行=NO             |
| EV=+0.157R | 评分=68 | 盘口确认=等待               |
| 卡点=waiting for alpha liquidity confirmation      |
+----------------------------------------------------+
```

The panel is concise and may wrap long blocker text onto its own line. It does not repeat the
full diagnostic report, which remains available in research logs.

## Ownership

- `src/app/display.rs`: Alpha signal panel formatting and ANSI emphasis.
- `src/app/cross_market_probability.rs`: XPA guidance and settlement panel formatting.
- `src/app/tests/display.rs` and focused XPA tests: plain-text and colored behavior.

## Safety

- No Alpha thresholds, market-state classification, registration, paper settlement, or live
  execution behavior changes.
- ANSI styling remains optional and respects `NO_COLOR` and non-terminal output.
- Candidate signals must explicitly say `执行=NO`; executable signals must explicitly say
  `执行=YES`.

## Verification

- Test candidate, executable-long, executable-short, and no-color output.
- Test XPA positive-edge guidance and ordinary `Calibrating/NoTrade` output.
- Test settlement emphasis without changing recorded settlement data.
- Run `cargo fmt --check`, focused display/XPA tests, full `cargo test`, and release build.
