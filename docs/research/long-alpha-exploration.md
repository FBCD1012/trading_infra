# Long Alpha Exploration Note

## Status

Research-only. No long-side rule in this note is connected to live execution.

Use this document to continue reviewing long-side candidates before any implementation decision.

## Current Conclusion

2026-06-20 update: the 500k public-kline retest shifted the usable research set toward short
10m-style holds. The current candidates are:

```text
Primary long research rule:
R2L-HQ-PB-DEEP
  best 10m-style result: risk=8bps hold=10m n=63 win=68.3% expectancy=+0.244R
  split check: risk=8bps hold=10m first_half=67.7%, second_half=68.8%

Exploratory long precision rule:
R2L-HQ-PB-DEEP-CONFIRM
  best observed: risk=8bps hold=8-12m n=37 win=73.0% expectancy=+0.314R
  status: promising but under-sampled; do not live-enable yet.

Primary short research rule:
R2S-ST-FAR
  best stable result: risk=8bps hold=8m n=113 win=67.3% expectancy=+0.228R
  meaning: A+ short continuation with 1m/5m Supertrend short and far distance.
```

Do not promote `R2L-HQ-PB-DEEP-CONFIRM` as a live rule until more sample is found. It now means
the deep pullback retest has at least one confirmation bar after the EMA/Supertrend touch; requiring
three bars was too slow for the 10m event-contract window and produced no usable 500k samples.

Update: the latest 500k TP/SL trade-sim run promoted three long-side candidates into named
research rules in `src/ruleset.rs`:

```text
R2L-ST-FAR
R2L-PB-DEEP
R2L-HQ-PB-DEEP
```

They are documented together with the short-side rule in:

```text
docs/research/alpha-ruleset-implementation-plan.md
```

These rules are still research-only. They are not connected to live execution.

The current long-side research has produced `n>=100` candidates that reach the 65% win-rate bar
under the TP/SL first-touch settlement model, but no long-side rule is live-ready yet.

The broad long candidates are weak in the 500k sample:

```text
R2L      = A+ scan minute 5 long
R2L-HQ   = R2L + fakeout_rate >= 0.5 + wick_noise <= 0.45
R3       = US session lower sweep reclaim long
R3-HQ    = R3 + low wick noise + near/mid entry distance + >=2 confirmations
```

Earlier 500k sample summary:

```text
R2L-HQ best broad area: about 50%-57% win rate depending on risk/hold
R3 broad area: about 30%-47% win rate depending on risk/hold
R3-HQ broad area: mostly weaker than R3
```

This means the existing lower-sweep long idea is not enough by itself. The promising results only appear after adding stronger context filters.

## Latest Large-Sample Discovery

After adding cross-context mining for `Supertrend + position/session/pullback-confirmation`, the 500k run surfaced two long-side candidate families that crossed the 65% bar at `n>=100`.

Command:

```bash
cargo run --release -- trade-sim-grid \
  --limit 500000 \
  --risk-bps 5,6,7,8,9,10,12,15,18,20 \
  --max-hold 3,5,8,10,12,15,20,30 \
  --payout-r 0.8 \
  --min-samples 100 \
  --min-win-rate 0.65
```

Important caveat:

```text
OI history fetch failed in this run, so the backtest used an empty OI sequence.
Treat these as research candidates until rerun with full OI history.
```

### Candidate L1: R2L-HQ Trend Continuation

This is the cleanest true long-side candidate:

```text
R2L-HQ|st=1m_long|5m_long
```

Meaning:

```text
grade == A+
scan_minute == 5
direction == Long
fakeout_rate >= 0.5
wick_noise <= 0.45
Supertrend(10,3) on 1m is Long
Supertrend(10,3) on 5m is Long
```

Observed result:

```text
risk=12bps hold=30m n=164 TP=108 SL=56 timeout=0 win=65.9% expectancy=+0.185R
```

The position compound produced the same sample:

```text
R2L-HQ|st=1m_long|5m_long|pos=upper_quarter
risk=12bps hold=30m n=164 win=65.9% expectancy=+0.185R
```

Interpretation:

```text
This is the first credible long continuation candidate with n>=100.
It is only barely over the 65% threshold.
Expectancy is positive but below the preferred +0.20R bar.
It depends on a 30m max hold, which is longer than the original 10m tactical window.
Do not promote until OI is available and fee/slippage sensitivity is added.
```

### Candidate L2: R3 Countertrend Reclaim

This candidate also crossed 65%, but it is not a clean trend-following long:

```text
R3|st=1m_short|5m_short
risk=12bps hold=30m n=143 TP=95 SL=48 timeout=0 win=66.4% expectancy=+0.196R
```

The more specific pullback-confirmation compound:

```text
R3|st=1m_short|5m_short|pb_confirm=none
risk=12bps hold=30m n=111 TP=73 SL=38 timeout=0 win=65.8% expectancy=+0.184R
```

Interpretation:

```text
This is a lower-sweep-reclaim / mean-reversion long while Supertrend is still short.
The result is interesting, but it is not a normal trend-following long.
It should be treated as a separate countertrend reclaim strategy, not mixed into R2L trend continuation.
```

### Candidate L3: Deep Pullback Retest

The deep pullback retest remains promising but under-sampled:

```text
R2L|pb=ema_long|depth=deep|touch=ema25+st|reclaim=yes|pb_confirm=none
risk=12bps hold=30m n=50 TP=36 SL=14 timeout=0 win=72.0% expectancy=+0.296R
```

The higher-quality R2L-HQ compound:

```text
R2L-HQ|st=1m_long|5m_long|pb_confirm=none
risk=12bps hold=30m n=76 TP=53 SL=23 timeout=0 win=69.7% expectancy=+0.255R
```

Interpretation:

```text
This is the best precision long pattern, but the sample is still too small.
It may become useful if larger history or more symbols can lift the sample above 100.
```

## Promising But Small Candidate

The best long-side discovery so far is:

```text
R2L-HQ|confirm=confirmed_2
```

Meaning:

```text
grade == A+
scan_minute == 5
direction == Long
fakeout_rate >= 0.5
wick_noise <= 0.45
consecutive_direction_scans == 2
```

Observed 500k examples:

```text
risk=8bps  hold=3m   n=30  TP=20  SL=7  timeout=3  win=66.7%  expectancy=+0.300R
risk=10bps hold=5m   n=30  TP=20  SL=6  timeout=4  win=66.7%  expectancy=+0.333R
risk=12bps hold=8m   n=30  TP=20  SL=6  timeout=4  win=66.7%  expectancy=+0.333R
risk=12bps hold=10m  n=30  TP=21  SL=6  timeout=3  win=70.0%  expectancy=+0.360R
```

This is not enough sample size for live execution. Treat it as a candidate to amplify and stress-test.

## Supertrend Follow-Up

Added research-only Supertrend dimensions:

```text
Supertrend(10,3) on futures 1m
Supertrend(10,3) on futures 5m
direction: Long / Short / Range
flip_age: fresh / recent / mature
distance from line: near / mid / far
```

The strongest small-sample long context became:

```text
R2L-HQ|st=1m_long|5m_long|st_flip=fresh|st_dist=far
```

500k sample examples with `min_samples=20`:

```text
risk=8bps  hold=5m  n=27  TP=19  SL=5  timeout=3  win=70.4%  expectancy=+0.378R
risk=9bps  hold=5m  n=27  TP=18  SL=6  timeout=3  win=66.7%  expectancy=+0.311R
risk=12bps hold=8m  n=27  TP=18  SL=5  timeout=4  win=66.7%  expectancy=+0.348R
```

This improves precision, but does not solve sample size.

When requiring `min_samples=100`, the broad Supertrend long contexts did not pass 65%:

```text
R2L-HQ|st=1m_long|5m_long, n=163, best observed win around 55.8%
R2L|st=1m_long|5m_long, n=239, best observed win around 48.5%
R2L-HQ|pos=upper_quarter / LongContinuation, n=186, best observed win around 57.0%
```

Interpretation:

```text
Supertrend is useful as a precision filter.
Supertrend alone was weak at short holds, but it becomes meaningful with the 30m hold window.
The cleanest long candidate is now R2L-HQ + 1m/5m Supertrend long.
```

## Pullback / Retest Follow-Up

Added research-only pullback dimensions:

```text
EMA stack: ema_long / ema_short / ema_mixed
pullback depth: shallow / mid / deep
touch: ema25 / supertrend / ema25+supertrend / none
reclaim: whether price reclaimed EMA7
combined with session / ATR / confirmation / Supertrend context
```

The best true long-side candidate remained under-sampled:

```text
R2L-HQ|pb=ema_long|depth=deep|touch=ema25+st|reclaim=yes
```

Observed 500k examples:

```text
risk=12bps hold=10m n=83 TP=55 SL=23 timeout=5 win=66.3% expectancy=+0.253R
risk=8bps  hold=5m  n=83 TP=52 SL=27 timeout=4 win=62.7% expectancy=+0.176R
risk=12bps hold=5m  n=83 TP=48 SL=19 timeout=16 win=57.8% expectancy=+0.234R
```

Adding session narrowed the sample further:

```text
R2L-HQ|pb=ema_long|depth=deep|touch=ema25+st|reclaim=yes|session=us
risk=8bps hold=5m n=38 win=71.1% expectancy=+0.358R
risk=9bps hold=5m n=38 win=65.8% expectancy=+0.289R
```

Interpretation:

```text
Pullback/retest is the best long-side direction so far.
It still fails the n>=100 validation bar.
Do not implement live yet.
```

Important caveat:

```text
The latest combination run reported an OI history fetch failure and used an empty OI sequence.
The candidate should be re-run with full OI history before treating the numbers as stable.
```

## Pullback Confirmation Follow-Up

Added `pb_confirm` to measure how many confirming candles appear after the most recent EMA25/Supertrend retest:

```text
none      = no confirmation candle after latest touch
first     = one confirming candle
second    = two confirming candles
third_plus = three or more confirming candles
```

For long signals, a confirming candle means:

```text
close >= EMA7
close >= open
```

The best true long-side confirmation candidate was:

```text
R2L-HQ|pb=ema_long|depth=deep|touch=ema25+st|reclaim=yes|pb_confirm=first
```

Observed 500k examples:

```text
risk=8bps  hold=3m  n=23 TP=18 SL=4 timeout=1 win=78.3% expectancy=+0.452R
risk=8bps  hold=5m  n=23 TP=18 SL=5 timeout=0 win=78.3% expectancy=+0.409R
risk=12bps hold=5m  n=23 TP=16 SL=4 timeout=3 win=69.6% expectancy=+0.383R
risk=12bps hold=10m n=37 TP=26 SL=8 timeout=3 win=70.3% expectancy=+0.346R
```

Interpretation:

```text
The first confirmation candle after deep EMA25/Supertrend retest improves precision.
It does not solve sample size.
This remains a research candidate, not a live rule.
```

The latest run again reported an OI history fetch failure, so the same caveat applies: re-run with full OI history before promoting any result.

## Secondary Candidate

One narrower context also appeared:

```text
R2L-HQ|session=us|atr=mid|dist=far|confirm=confirmed_3plus
```

Observed examples:

```text
risk=8bps  hold=5m   n=20  win=65.0%  expectancy=+0.220R
risk=12bps hold=10m  n=20  win=70.0%  expectancy=+0.260R
```

This is even smaller than the confirmed_2 candidate. It should not be treated as a rule yet.

## Rejected Long Candidate

`R3` / `R3-HQ` is not currently good enough.

Reason:

- It starts from a sensible market idea: lower sweep reclaim long.
- But in the current data, the broad rule loses too often.
- The high-quality filter reduced sample size without improving win rate enough.

Current action:

```text
Do not promote R3 or R3-HQ into live execution.
Keep them as research labels only.
```

## Next Research Direction

The long side likely needs a stronger trend-following confirmation rather than only a sweep-reclaim pattern.

Recommended next dimensions:

- EMA7/25/99 alignment from the 35K structure window.
- Pullback depth after A+ long signal.
- Whether the entry occurs after the first impulse or after a retest.
- Higher-sample trend continuation filters that can keep n>=100.

## Validation Bar Before Implementation

Do not implement a long rule live until it passes:

```text
sample size >= 100
win rate >= 65%
expectancy > +0.20R
stable across nearby risk_bps and hold_minutes
not only one narrow session artifact
passes fee/slippage sensitivity later
```

Current state:

```text
R2L-HQ + 1m/5m Supertrend long is the first n>=100 long candidate to pass 65%, but only at 30m hold and without OI history.
R2L-HQ + deep EMA/Supertrend retest is the best long research lead, but still under n>=100.
R2L-HQ + deep retest + first confirmation is cleaner, but still much smaller than n>=100.
R3 countertrend reclaim crossed 65% at 30m hold, but it is not a normal trend-following long and needs separate review.
R3-HQ is not acceptable.
```

## 2026-06-20 Follow-up: R2L-HQ-ST-UPPER

After pulling the local backtest cache to 200k futures/spot 1m candles, the long side was re-tested
under the fixed event-contract payout model:

```text
TP=+0.8R
SL=-1.0R
entry_mode=StructureEntry
sample=200000 1m candles
```

The strongest long-side research candidate is no longer the old broad long rule. It is:

```text
R2L-HQ-ST-UPPER
```

Definition:

```text
direction = Long
quality = fakeout_rate >= 0.50 and wick_noise <= 0.45
35K bias = LongContinuation or LongSweepReclaim
Supertrend = 1m Long and 5m Long
35K position = upper quarter, position_in_range >= 0.75
```

Interpretation:

```text
This is not a dip-buy rule.
It is a high-quality bullish continuation rule after price has already reached the upper part of
the 35K range.
```

Best 200k grid result:

```text
risk=15bps hold=15m
R2L-HQ-ST-UPPER n=57 TP=39 SL=9 timeout=9
win=68.4%
expectancy=+0.389R
```

Nearby configurations:

```text
risk=15bps hold=20m n=57 win=70.2% expectancy=+0.368R
risk=13bps hold=15m n=57 win=70.2% expectancy=+0.333R
risk=12bps hold=15m n=57 win=68.4% expectancy=+0.284R
```

Split validation:

```text
risk=15bps hold=15m
all         n=53 win=67.9% expectancy=+0.374R
first_half  n=26 win=65.4% expectancy=+0.369R
second_half n=27 win=70.4% expectancy=+0.378R

risk=13bps hold=15m
all         n=53 win=69.8% expectancy=+0.313R
first_half  n=26 win=69.2% expectancy=+0.285R
second_half n=27 win=70.4% expectancy=+0.341R
```

Decision:

```text
Promote to research rule.
Do not enable in live/default alpha.enabled yet.
Require more samples or overnight paper validation before live use.
```

Current implementation status:

```text
R2L-HQ-ST-UPPER is implemented as a pluggable AlphaRule.
It can be enabled explicitly through config alpha.enabled for research.
Default live config still only enables R2S-HQ.
```

## 2026-06-20 Follow-up: 10m Event-Contract Focus

The long-side research was re-run on the complete local 200k candle cache with a tighter event-contract
grid around 10 minutes:

```text
sample=200000 1m candles
TP=+0.8R
SL=-1.0R
risk_bps=8,10,11,12,13,14,15,16,18,20
hold=8m,10m,12m,15m
candidate_jsonl=logs/long_alpha_candidates_200k_10m_focus.jsonl
```

Core result for the current best long research rule:

```text
R2L-HQ-ST-UPPER

risk=15bps hold=10m n=49 TP=32 SL=7 timeout=10
win=65.3%
expectancy=+0.380R
split:
  first_half  n=24 win=62.5% expectancy=+0.375R
  second_half n=25 win=68.0% expectancy=+0.384R
```

The cleaner split result is slightly longer than the strict 10m hold:

```text
risk=13bps hold=12m n=49 TP=35 SL=11 timeout=3
win=71.4%
expectancy=+0.347R
split:
  first_half  n=24 win=70.8% expectancy=+0.317R
  second_half n=25 win=72.0% expectancy=+0.376R
```

Interpretation:

```text
For strict 10m event settlement, R2L-HQ-ST-UPPER is viable but still sample-thin.
The 12m version is more stable, but it no longer maps perfectly to a fixed 10m settlement.
Do not live-enable the long side yet.
Use paper validation first, especially for the strict 10m variant.
```

Current long-side promotion status:

```text
Research rule: yes
Live default: no
Paper-test candidate: yes, preferably risk=15bps hold=10m for strict 10m testing
Robust research candidate: risk=13bps hold=12m
Minimum next bar: collect more live/paper samples or extend clean historical cache beyond 200k
```

## 2026-06-20 Follow-up: Micro Tuning

The 10m-focused grid was micro-tuned around the current best long candidate:

```text
sample=200000 1m candles
risk_bps=12,12.5,13,13.5,14,14.5,15,15.5,16
hold=9m,10m,11m,12m,13m
candidate_jsonl=logs/long_alpha_candidates_200k_micro_10m.jsonl
```

Strict 10m settlement:

```text
R2L-HQ-ST-UPPER

risk=14.5bps hold=10m n=47 TP=31 SL=7 timeout=9
win=66.0%
expectancy=+0.379R
split:
  first_half  n=23 win=60.9% expectancy=+0.357R
  second_half n=24 win=70.8% expectancy=+0.400R

risk=15.0bps hold=10m and risk=15.5bps hold=10m produced the same result.
```

More balanced slightly-longer event hold:

```text
risk=13bps hold=12m n=47 TP=33 SL=11 timeout=3
win=70.2%
expectancy=+0.328R
split:
  first_half  n=23 win=69.6% expectancy=+0.296R
  second_half n=24 win=70.8% expectancy=+0.358R

risk=13bps hold=13m produced the same TP/SL/timeout result.
```

Additional filters discovered:

```text
session=us can lift the long result to 85.7%, but only n=21.
st_dist=far can lift the long result to around 79.2%, but only n=24.
deep EMA/Supertrend retest remains very strong, but only n=22-23.
```

Micro-tuning decision:

```text
Do not add session=us or st_dist=far as live filters yet; sample is too small.
For strict 10m paper testing, prefer risk=15bps hold=10m.
For research scoring, risk=13bps hold=12m is the cleaner balanced reference.
Long side still remains paper/research only until larger sample or live paper evidence confirms it.
```

## 2026-06-20 Follow-up: 250k Sample Expansion

The historical cache was expanded from a complete 200k sample to a complete 250k sample:

```text
futures_1m=250000
spot_1m=250000
futures_5m=50110
candidate_jsonl=logs/long_alpha_candidates_250k_micro_try.jsonl
```

Attempting 300k hit Binance rate limiting:

```text
HTTP 418 I'm a teapot on fapi continuousKlines
```

Because of this, 250k is the current clean local research limit.

Expanded-sample result:

```text
R2L-HQ-ST-UPPER core weakened after more data.

risk=13bps hold=12m n=59 TP=37 SL=15 timeout=7
win=62.7%
expectancy=+0.247R
```

This means the earlier 200k result was likely optimistic for the broad `R2L-HQ-ST-UPPER` core rule.

The tested small filters behaved as follows:

```text
session=us
  n=33
  win=69.7%
  expectancy=+0.315R

st_dist=far
  n=36
  win=69.4%
  expectancy=+0.333R at risk=14.5-15.5bps hold=13m
  n=31
  win=74.2%
  expectancy=+0.432R for R2L-HQ-ST-UPPER + st_dist=far

deep EMA/Supertrend retest
  n=33
  win=75.8%
  expectancy=+0.394R at risk=13bps hold=10m
```

Decision update:

```text
Do not live-enable the broad R2L-HQ-ST-UPPER core rule.
Do not live-enable session=us alone.
Do not live-enable st_dist=far alone.
The strongest long research lead is now the deep EMA/Supertrend retest family, not the broad upper-range continuation rule.
Next step should test a dedicated long rule around:
  Long continuation
  1m/5m Supertrend long
  deep EMA/Supertrend pullback
  reclaim/confirmation
  optional st_dist=far or US session as secondary scoring, not hard live filters
```

## 2026-06-20 Follow-up: 500k Public-Data Recheck

The local cache was expanded from Binance public kline archives instead of REST pagination:

```text
source=https://data.binance.vision
futures 1m=500000 candles
futures 5m=100200 candles
spot 1m=500000 candles
candidate_jsonl=logs/long_alpha_candidates_500k_public.jsonl
```

Cache ranges:

```text
futures 1m: 2025-07-06 18:40 .. 2026-06-18 23:59 UTC
futures 5m: 2025-07-06 02:00 .. 2026-06-18 23:55 UTC
spot 1m:    2025-07-07 18:40 .. 2026-06-19 23:59 UTC
```

Important reversal:

```text
The 200k R2L-HQ-ST-UPPER result did not survive the 500k recheck.
At risk=15bps hold=10m:
  R2L-HQ-ST-UPPER n=118 win=48.3% expectancy=+0.124R

This rule must not be promoted into live execution.
```

Best long-side 500k candidates:

```text
R2L-HQ-PB-DEEP
  risk=13bps hold=10m n=63 win=66.7% expectancy=+0.279R
  risk=13bps hold=12m n=63 win=66.7% expectancy=+0.263R
  risk=14bps hold=10m n=63 win=65.1% expectancy=+0.267R

R2L-ST-FAR
  risk=13bps hold=10m n=72 win=62.5% expectancy=+0.181R

R2L-PB-DEEP
  risk=13bps hold=10m n=77 win=62.3% expectancy=+0.187R
```

Interpretation:

```text
The long side is weaker than the 200k test suggested.
The continuation-at-upper-range rule was a sample artifact.
The only long rule near the target is the deep EMA/Supertrend pullback reclaim rule.
It has n=63 and can cross 65% in a few configurations, but it is still not broad enough for live.
```

Updated decision:

```text
Do not live-enable R2L-HQ-ST-UPPER.
Keep researching R2L-HQ-PB-DEEP as the main long candidate.
Require split validation and paper/live evidence before enabling any long strategy.
```
# Historical Research Notice

This document preserves superseded TP/SL experiments for audit history. The executable TP/SL model
and commands were removed on 2026-07-22; current research uses fixed 600-second settlement only.
