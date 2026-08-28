# Alpha Ruleset Implementation Plan

## Status

Research and review document. These rules are not wired into live execution.

The current implementation only adds named candidate rules to the research validator in
`src/ruleset.rs`. Live strategy execution in `src/app.rs` is unchanged.

## Current Rule Map

### Short Rule: R2S-HQ

Name: A+ mid-window high-quality short.

Intent: trade failed upside continuation / upper-side rejection in a strong bearish A+ context.

Definition:

```text
grade == A+
scan_minute == 5
direction == Short
fakeout_rate >= 0.5
wick_noise <= 0.45
```

Primary research note:

```text
docs/research/r2s-hq-short-alpha.md
```

Preferred research parameters:

```text
risk_bps = 8
max_hold_minutes = 8 to 15
payout_r = 0.8
```

Interpretation: short-side alpha is narrow and context-dependent. A+ alone is not enough.

### Long Rule: R2L-ST-FAR

Name: A+ mid-window Supertrend-aligned far-distance long.

Intent: trend-following long after an A+ long decision, where both 1m and 5m Supertrend agree and
price is not sitting too close to the Supertrend line.

Definition:

```text
grade == A+
scan_minute == 5
direction == Long
supertrend_1m_direction == Long
supertrend_5m_direction == Long
min(abs(supertrend_1m_distance_bps), abs(supertrend_5m_distance_bps)) > 25
```

Latest 500k trade-sim evidence:

```text
risk=13bps hold=15m n=110 win=68.2% expectancy=+0.255R
risk=13bps hold=20m n=110 win=69.1% expectancy=+0.253R
risk=13bps hold=25m n=110 win=69.1% expectancy=+0.253R
```

Interpretation: this is the current best long-side base rule. It has enough sample size and holds
above the 65% win-rate target across nearby holds.

### Long Rule: R2L-PB-DEEP

Name: A+ mid-window deep pullback reclaim long.

Intent: buy a strong A+ long context only after price has made a deep pullback into EMA25 and
Supertrend, then reclaimed EMA7.

Definition:

```text
grade == A+
scan_minute == 5
direction == Long
ema_stack_direction == Long
pullback_depth_bps > 35
pullback_touch_ema25 == true
pullback_touch_supertrend_1m == true
pullback_reclaim_ema7 == true
```

Latest 500k trade-sim evidence:

```text
risk=13bps hold=30m n=120 win=68.3% expectancy=+0.238R
risk=13bps hold=35m n=120 win=68.3% expectancy=+0.230R
risk=13bps hold=40m n=120 win=68.3% expectancy=+0.230R
```

Interpretation: this is the broader deep-retest long rule. It has better sample size than the HQ
variant and remains above the win-rate target.

### Long Rule: R2L-HQ-PB-DEEP

Name: A+ mid-window high-quality deep pullback reclaim long.

Intent: stricter version of `R2L-PB-DEEP`, requiring the original high-quality fakeout / wick
condition.

Definition:

```text
grade == A+
scan_minute == 5
direction == Long
fakeout_rate >= 0.5
wick_noise <= 0.45
ema_stack_direction == Long
pullback_depth_bps > 35
pullback_touch_ema25 == true
pullback_touch_supertrend_1m == true
pullback_reclaim_ema7 == true
```

Latest 500k trade-sim evidence:

```text
risk=13bps hold=30m n=100 win=70.0% expectancy=+0.270R
risk=13bps hold=10m n=100 win=65.0% expectancy=+0.270R
risk=13bps hold=12m n=100 win=66.0% expectancy=+0.268R
risk=13bps hold=15m n=100 win=67.0% expectancy=+0.266R
```

Interpretation: this is the current highest-quality long rule. It is exactly at the `n>=100`
sample threshold, so it should be reviewed more carefully before live integration.

## Important Methodology Note

The long-side alpha does not come from simple fixed-horizon direction prediction.

`ruleset validate` shows broad `R2L` direction accuracy is around the mid-50% range. The 65%+
results appear under the trade settlement model:

```text
TP = +0.8R
SL = -1R
same-candle TP/SL conflict = stop first
entry mode = StructureEntry
```

So the long-side edge is better described as:

```text
structure entry quality + risk radius + first touch of +0.8R before -1R
```

not:

```text
generic prediction that price will be higher after N minutes
```

## Implementation Boundary

Implemented now:

```text
src/ruleset.rs
tests/ruleset.rs
```

Not implemented now:

```text
src/app.rs live execution
src/state/classifier.rs grading logic
market order / alert execution
position sizing
```

The rules are available for research validation and reporting only.

## Current Research Commands

Broad long-side TP/SL grid:

```bash
cargo run --release -- trade-sim-grid \
  --limit 500000 \
  --risk-bps 9,10,11,12,13,14,15,16,17,18 \
  --max-hold 8,10,12,15,20,25,30,35,40,50,60 \
  --payout-r 0.8 \
  --min-samples 50 \
  --min-win-rate 0.65 \
  --candidate-jsonl logs/long_candidates_broad.jsonl
```

Named ruleset direction validation:

```bash
cargo run --release -- ruleset validate \
  --mode direction \
  --limit 500000 \
  --horizons 10,12,15,20,25,30,40,60 \
  --payout-odds 0.8 \
  --min-samples 80 \
  --min-win-rate 0.65
```

Named ruleset TP/SL first-touch validation with time split:

```bash
cargo run --release -- ruleset validate \
  --mode trade-sim \
  --limit 500000 \
  --risk-bps 13 \
  --max-hold 30 \
  --payout-r 0.8 \
  --min-samples 80 \
  --min-win-rate 0.65 \
  --split-halves
```

This validates `R2L-ST-FAR`, `R2L-PB-DEEP`, and `R2L-HQ-PB-DEEP` under the same
`+0.8R before -1R` settlement model used during discovery. The split rows are:

```text
all
first_half
second_half
```

Latest 500k named TP/SL split check at `risk=13bps`, `hold=30m`, `payout=0.8R`:

```text
R2L-HQ-PB-DEEP all         n=83  win=71.1% expectancy=+0.292R
R2L-HQ-PB-DEEP first_half  n=41  win=68.3% expectancy=+0.229R
R2L-HQ-PB-DEEP second_half n=42  win=73.8% expectancy=+0.352R

R2L-PB-DEEP all            n=99  win=67.7% expectancy=+0.228R
R2L-PB-DEEP first_half     n=49  win=63.3% expectancy=+0.139R
R2L-PB-DEEP second_half    n=50  win=72.0% expectancy=+0.316R

R2L-ST-FAR all             n=92  win=67.4% expectancy=+0.213R
R2L-ST-FAR first_half      n=46  win=63.0% expectancy=+0.135R
R2L-ST-FAR second_half     n=46  win=71.7% expectancy=+0.291R
```

Interpretation: `R2L-HQ-PB-DEEP` is the cleanest long rule at this setting because both halves
remain above 65%. `R2L-PB-DEEP` and `R2L-ST-FAR` pass on the full sample, but their first halves are
closer to 63%, so they need risk/hold stress before any shadow-mode discussion.

Latest 500k named TP/SL grid stress:

```bash
cargo run --release -- ruleset validate \
  --mode trade-sim-grid \
  --limit 500000 \
  --risk-bps 10,11,12,13,14,15,16 \
  --max-hold 10,15,20,25,30,35,40 \
  --payout-r 0.8 \
  --min-samples 40 \
  --min-win-rate 0.65 \
  --split-halves
```

Strongest observed regions:

```text
R2L-HQ-PB-DEEP
  Best current long rule.
  Stable region: risk=11-13bps, hold=15-40m.
  Cleanest point: risk=13bps, hold=30-40m.
  Example risk=13 / hold=30:
    all=71.4%, first_half=66.7%, second_half=76.1%, expectancy=+0.297R

R2L-PB-DEEP
  Works best around risk=12bps.
  Stable region: risk=12bps, hold=15-40m.
  risk=13bps often fails first_half by a small margin around 64.8%.
  Example risk=12 / hold=30:
    all=68.8%, first_half=66.7%, second_half=70.9%, expectancy=+0.239R

R2L-ST-FAR
  Works best around risk=12-13bps.
  Stable region: risk=12bps hold=15-40m, or risk=13bps hold=15-40m.
  risk=10-11bps is too tight; risk=14bps+ weakens first_half.
  Example risk=13 / hold=30:
    all=69.3%, first_half=66.0%, second_half=72.5%, expectancy=+0.248R
```

Research conclusion after grid stress:

```text
Primary long candidate: R2L-HQ-PB-DEEP, risk=13bps, hold=30m.
Secondary long candidate: R2L-PB-DEEP, risk=12bps, hold=30m.
Secondary long candidate: R2L-ST-FAR, risk=13bps, hold=30m.
```

## Review Criteria Before Live Integration

A candidate can move from research to shadow mode only if it passes:

```text
sample size >= 100
trade-sim win rate >= 65%
trade-sim expectancy > +0.20R
stable across nearby risk_bps and hold_minutes
not dependent on one extremely narrow subgroup
fees/slippage sensitivity reviewed
live shadow logs collected
```

## Recommended Next Steps

1. Run named TP/SL validation over the 500k sample and record `all / first_half / second_half`.

   Goal: verify whether the 65% region survives both halves. A rule that only passes `all` but fails
   either half should stay in research.

2. Stress `risk_bps` and `hold` locally around the best zones.

   Current preferred long settings:

```text
R2L-ST-FAR: risk=13bps, hold=15m to 25m
R2L-PB-DEEP: risk=12bps to 13bps, hold=30m to 40m
R2L-HQ-PB-DEEP: risk=13bps, hold=10m to 30m
```

3. Keep live execution disabled until shadow mode has enough samples.

   These are now real candidate rules, but still research-stage rules.
# Historical Research Notice

This document preserves superseded TP/SL experiments for audit history. The executable TP/SL model
and commands were removed on 2026-07-22; current research uses fixed 600-second settlement only.
