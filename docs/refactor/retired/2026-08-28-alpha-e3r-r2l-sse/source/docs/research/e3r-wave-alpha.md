# E3R Wave Alpha Research

## Purpose

E3R means Elliott-style three-push impulse plus one controlled retrace. It is a research Alpha for 10 minute event-contract testing, not a live execution rule yet.

## Rule Definition

The feature layer scans the latest 40 closed 1m futures candles:

- First 30 candles are split into three 10 candle chunks.
- Long pattern requires rising chunk highs and lows.
- Short pattern requires falling chunk lows and highs.
- Impulse must be at least 40bps.
- The last 10 candle retrace must be 5bps or more.
- Retrace depth must be 12% to 70% of the impulse.
- Sentiment score must be at least 65.

Sentiment score uses:

- EMA7/EMA25/EMA99 alignment.
- 1m Supertrend direction.
- 5m Supertrend direction.
- Futures 5m return.
- Spot 5m return as confirmation.

## Alpha IDs

- `E3R-LONG`: three-push up, controlled pullback, bullish sentiment.
- `E3R-SHORT`: three-push down, controlled pullback, bearish sentiment.
- `E3R-LONG-PB-CONFIRM`: E3R long plus Asia session, mid EMA25-only pullback, ATR mid, and 3+ directional confirmations in backtest validation.
- `E3R-SHORT-PB-CONFIRM`: E3R short plus US session, mid EMA25-only pullback, ATR mid, and 3+ directional confirmations in backtest validation.

All E3R rules are registered in `alpha.research` only. They are not enabled for live execution by default.

## 500k 10m Backtest

Command:

```bash
cargo run --release -- trade-sim-grid \
  --limit 500000 \
  --risk-bps 10,12,13 \
  --max-hold 10 \
  --payout-r 0.8 \
  --min-samples 20 \
  --min-win-rate 0.55
```

Named rule results:

| Rule | Risk | Samples | Win Rate | Expectancy | Status |
| --- | ---: | ---: | ---: | ---: | --- |
| E3R-SHORT | 10bps | 223 | 59.2% | +0.151R | Keep |
| E3R-SHORT | 12bps | 223 | 55.6% | +0.135R | Keep |
| E3R-SHORT | 13bps | 223 | 54.7% | +0.142R | Watch |
| E3R-LONG | 10bps | 190 | 51.1% | -0.018R | Downgrade |
| E3R-LONG | 12bps | 190 | 53.2% | +0.088R | Watch |
| E3R-LONG | 13bps | 190 | 53.2% | +0.120R | Watch |

Split-half validation:

| Rule | Risk | First Half | Second Half | Read |
| --- | ---: | ---: | ---: | --- |
| E3R-SHORT | 10bps | 64.9% | 53.6% | positive, unstable |
| E3R-SHORT | 12bps | 63.1% | 48.2% | unstable |
| E3R-SHORT | 13bps | 61.3% | 48.2% | unstable |
| E3R-LONG | 10bps | 47.4% | 54.7% | weak |
| E3R-LONG | 12bps | 49.5% | 56.8% | weak |
| E3R-LONG | 13bps | 49.5% | 56.8% | weak |

## Best Sub-Filters Found

The raw E3R rules are not strong enough for live execution. The useful sub-filters have now been promoted to named research rules:

- `E3R-SHORT-PB-CONFIRM`
  - US session.
  - EMA stack short.
  - Pullback depth 12-35bps.
  - Touched EMA25 only, not Supertrend.
  - Reclaimed EMA7.
  - ATR 6-14bps.
  - 3+ same-direction confirmations in backtest validation.
- `E3R-LONG-PB-CONFIRM`
  - Asia session.
  - EMA stack long.
  - Pullback depth 12-35bps.
  - Touched EMA25 only, not Supertrend.
  - Reclaimed EMA7.
  - ATR 6-14bps.
  - 3+ same-direction confirmations in backtest validation.

## Sub-Strategy 500k 10m Backtest

Command:

```bash
cargo run --release -- trade-sim-grid \
  --limit 500000 \
  --risk-bps 8,10,12,13 \
  --max-hold 10 \
  --payout-r 0.8 \
  --min-samples 10 \
  --min-win-rate 0.55
```

Named sub-rule results:

| Rule | Risk | Samples | Win Rate | Expectancy | Status |
| --- | ---: | ---: | ---: | ---: | --- |
| E3R-SHORT-PB-CONFIRM | 8bps | 23 | 87.0% | +0.565R | Keep |
| E3R-SHORT-PB-CONFIRM | 10bps | 23 | 87.0% | +0.565R | Keep |
| E3R-SHORT-PB-CONFIRM | 12bps | 23 | 87.0% | +0.565R | Keep |
| E3R-SHORT-PB-CONFIRM | 13bps | 23 | 87.0% | +0.609R | Keep |
| E3R-LONG-PB-CONFIRM | 8bps | 20 | 75.0% | +0.400R | Keep |
| E3R-LONG-PB-CONFIRM | 10bps | 20 | 75.0% | +0.400R | Keep |
| E3R-LONG-PB-CONFIRM | 12bps | 20 | 80.0% | +0.590R | Keep |
| E3R-LONG-PB-CONFIRM | 13bps | 20 | 75.0% | +0.500R | Keep |

Split-half validation:

| Rule | Risk | First Half | Second Half | Read |
| --- | ---: | ---: | ---: | --- |
| E3R-SHORT-PB-CONFIRM | 8bps | 81.8% | 91.7% | strong but small n |
| E3R-SHORT-PB-CONFIRM | 10bps | 81.8% | 91.7% | strong but small n |
| E3R-SHORT-PB-CONFIRM | 12bps | 81.8% | 91.7% | strong but small n |
| E3R-SHORT-PB-CONFIRM | 13bps | 81.8% | 91.7% | strong but small n |
| E3R-LONG-PB-CONFIRM | 8bps | 90.0% | 60.0% | usable, weaker second half |
| E3R-LONG-PB-CONFIRM | 10bps | 80.0% | 70.0% | stable enough for paper |
| E3R-LONG-PB-CONFIRM | 12bps | 90.0% | 70.0% | best long setting |
| E3R-LONG-PB-CONFIRM | 13bps | 90.0% | 60.0% | usable, weaker second half |

## Current Verdict

Raw E3R is useful as a feature and research Alpha, but not ready as a raw live rule.

The sub-strategy layer is much stronger:

- `E3R-SHORT-PB-CONFIRM` is the best E3R candidate.
- `E3R-LONG-PB-CONFIRM` is viable for paper, with 12bps looking best.
- Both still have small sample size and should not skip paper validation.

Best next step:

- Keep `E3R-LONG` and `E3R-SHORT` in research.
- Keep `E3R-LONG-PB-CONFIRM` and `E3R-SHORT-PB-CONFIRM` in research.
- Paper-test the sub-strategies before any live execution.
- Prefer short-side paper priority first because split-halves are stronger.
# Historical Research Notice

This document preserves superseded TP/SL experiments for audit history. The executable TP/SL model
and commands were removed on 2026-07-22; current research uses fixed 600-second settlement only.
