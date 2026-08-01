# R2S-HQ Short Alpha Research Note

## Status

Research-only. This rule is not connected to live execution.

Use this document as the implementation reference if the rule is later approved for live strategy integration.

## Strategy ID

`R2S-HQ`

Name: A+ mid-window high-quality short

Intent: trade short only when a 10-minute event window produces a strong A+ bearish setup, with high fakeout context but low wick noise.

## Rule Definition

Current research implementation:

```text
grade == A+
scan_minute == 5
direction == Short
fakeout_rate >= 0.5
wick_noise <= 0.45
```

The rule exists in:

- `src/ruleset.rs`
- `src/trade_sim.rs`
- `tests/ruleset.rs`
- `tests/trade_sim.rs`

It is intentionally not present in:

- `src/app.rs`
- `src/state/classifier.rs`
- `src/types.rs`

## Backtest Method

Command family:

```bash
cargo run --release -- trade-sim-grid \
  --limit 500000 \
  --risk-bps 7,8 \
  --max-hold 15,20,30 \
  --payout-r 0.8 \
  --min-samples 200 \
  --min-win-rate 0.65
```

Settlement model:

- Take profit: `+0.8R`
- Stop loss: `-1R`
- Conservative same-candle handling: stop loss wins if TP and SL are both touched in the same candle.
- Historical盘口, fees, slippage, and live latency are not included.

Entry mode:

- `StructureEntry`
- Counts only samples where the structure entry zone is touched.

## Evidence Snapshot

500k 1m candle sample, `risk=8bps`:

```text
hold=5m   n=224 TP=148 SL=66 timeout=10 win=66.1% expectancy=+0.234R
hold=8m   n=224 TP=150 SL=69 timeout=5  win=67.0% expectancy=+0.228R
hold=10m  n=224 TP=150 SL=71 timeout=3  win=67.0% expectancy=+0.219R
hold=12m  n=224 TP=151 SL=72 timeout=1  win=67.4% expectancy=+0.218R
hold=15m  n=224 TP=151 SL=73 timeout=0  win=67.4% expectancy=+0.213R
hold=30m  n=224 TP=151 SL=73 timeout=0  win=67.4% expectancy=+0.213R
```

250k stability check, `risk=8bps`:

```text
hold=5m   n=119 win=70.6% expectancy=+0.304R
hold=8m   n=119 win=70.6% expectancy=+0.287R
hold=10m  n=119 win=70.6% expectancy=+0.279R
hold=15m  n=119 win=71.4% expectancy=+0.286R
hold=30m  n=119 win=71.4% expectancy=+0.286R
```

100k near-sample check:

```text
R2S-HQ n=48, win around 79%, insufficient sample size.
```

## Interpretation

The alpha is concentrated in a narrow short-side regime. Broad A/A-/B grading is not enough.

Observed pattern:

- A+ alone is not sufficient.
- A+ at scan minute 5 is better.
- Short direction improves the sample.
- High fakeout with low wick noise is the strongest tested filter.

The `fakeout_rate >= 0.5` condition should not be interpreted as generally bullish or bearish. In this rule it appears useful because the short setup is catching failed upside continuation / upper-side rejection behavior.

## Suggested Initial Parameters

For future live implementation review:

```text
risk_bps = 8
max_hold_minutes = 8 to 15
payout_r = 0.8
```

Preference:

- `hold=8m` gives strong win rate with shorter exposure.
- `hold=15m` removes timeouts in the current 500k sample but holds risk longer.

Do not implement both without a selection rule.

## Required Live Gates Before Execution

If approved later, live execution should still require all of the following:

```text
R2S-HQ rule matched
DataConfidence::High
latency.is_execution_grade == true
depth / aggTrade / bookTicker fresh
35K structure not conflicting
current price inside short entry zone
safety_buffer >= B
not near settlement / hard risk block
dry-run review completed
```

## Non-Goals

This rule should not:

- Open long trades.
- Apply to all A+ signals.
- Apply to all fakeout-high environments.
- Override盘口 freshness or safety buffer gates.
- Replace the existing candidate position display.

## Open Risks

- No fee/slippage model yet.
- No historical order book replay yet.
- No real fill model.
- Same-candle TP/SL uses conservative stop-first logic, but live sequencing may differ.
- Rule may be regime-sensitive.
- Current sample is BTCUSDT only.

## Review Checklist Before Live Integration

- Re-run 500k backtest.
- Re-run after adding fees/slippage assumptions.
- Compare `hold=8m` vs `hold=15m`.
- Add historical盘口 or proxy liquidity confirmation if available.
- Add shadow-mode logging for at least several live sessions.
- Only then consider execution integration.
# Historical Research Notice

This document preserves superseded TP/SL experiments for audit history. The executable TP/SL model
and commands were removed on 2026-07-22; current research uses fixed 600-second settlement only.

