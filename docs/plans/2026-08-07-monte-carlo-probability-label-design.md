# Monte Carlo Probability Label Design

## Problem

The Crowd Entry freeze card shows three different probability families close together:

- conditional follow/opposite path probabilities;
- simulated crowd activation distribution;
- terminal UP/DOWN contract probabilities.

The current labels make `空 100%` look like the final market-direction probability even when the terminal Monte Carlo result is `DOWN 59% / UP 41%`.

## Display decision

The terminal contract probability becomes the clearly marked conclusion block:

```text
│ ★ 蒙特卡洛结算概率  DOWN 59.0%（主方向）｜UP 41.0%
│   主方向置信区间    DOWN 56.1%–62.9%
│   明确结论          偏空｜研究概率｜未校准
```

The dominant side is whichever of UP or DOWN has the larger terminal probability. The existing confidence interval is stored for UP; when DOWN is dominant, the displayed DOWN interval is the exact complement `[1 - up_high, 1 - up_low]`.

`散户方向概率` is renamed to `散户激活分布`, making it explicit that LONG/SHORT/未激活 describes simulated crowd activation, not terminal settlement direction.

## Safety

This is a display-only change in `src/crowd_entry/display.rs`. It does not change Monte Carlo inputs, simulation, probability values, advice thresholds, lifecycle state, or strategy decisions.
