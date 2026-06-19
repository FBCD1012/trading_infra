# Long Alpha Exploration Note

## Status

Research-only. No long-side rule in this note is connected to live execution.

Use this document to continue reviewing long-side candidates before any implementation decision.

## Current Conclusion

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
