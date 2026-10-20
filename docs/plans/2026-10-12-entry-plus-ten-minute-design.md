# Entry-Plus-Ten-Minute Rolling Decision Design

## Objective

Build a new research-only decision pipeline whose prediction contract matches the intended trade:

- decide once at `T0 + 181s` for each ten-minute source window;
- use the first causally observed BTCUSDT perpetual `aggTrade` at or after the decision as the entry reference;
- predict the direction from that entry reference to the first valid perpetual `aggTrade` at or after `entry_event_time + 600s`;
- retain the existing fixed-window M2/M3 + Path model only as an input feature and benchmark, never as the final entry probability;
- remain `RESEARCH ONLY · NO TRADE` until independent Future OOS evidence is sufficient and the user explicitly promotes it.

This is a distinct target from the existing `T0 -> T0+600s` contract. Artifacts, schemas, output directories, reports, and CLI language must never mix the two.

## Chosen Approach

Train a direct rolling-entry model rather than adding another heuristic gate to the fixed-window probability.

Rejected alternatives:

1. A residual gate over the fixed-window model would retain the wrong probability meaning.
2. Voting between fixed-window and rolling-window predictions would combine incompatible targets and make calibration difficult to interpret.

The fixed-window prediction remains useful context: it can describe the broader window state, but the rolling model must learn whether that state still offers edge from the actual entry price.

## Time And Price Contract

For source window start `T0`:

1. Feature cutoff and planned decision time: `T0 + 181_000ms`.
2. Prospective admission deadline: `T0 + 182_000ms`.
3. Entry reference: first committed BTCUSDT perpetual `aggTrade` with exchange event time at or after the planned decision time and received prospectively during the admitted run.
4. Target instant: `entry_event_time + 600_000ms`.
5. Target reference: first committed BTCUSDT perpetual `aggTrade` at or after the target instant.
6. Entry or target reference more than 2,000ms after its requested instant makes the row unavailable; no interpolation or later backfill may turn a missed prospective prediction into Future OOS.
7. `UP` means target price is greater than entry price, `DOWN` means lower, and an identical tick is recorded as `FLAT` and excluded from binary probability metrics while remaining visible in counts.

Both references persist aggregate trade identity, exchange event time, local receive time, price, source generation, and Raw Tape durable sequence. The target label is unavailable to inference and is joined only by the settlement owner after prediction persistence.

## Feature Contract

All inference features must have `as_of <= planned_decision_time` except the entry reference itself, which supplies only the entry price/time identity and no post-decision path information.

The first version contains:

- frozen original M2/M3 + Path probabilities and their delta, treated as features rather than final probabilities;
- the complete M2 and M3 path vector already available before the cutoff;
- observed trade pressure, displacement, response efficiency, acceleration, and multi-scale trade state;
- causal microstructure summaries over 5/15/30/60/120/180 seconds, including trade count, quote volume, signed aggressive notional, displacement, range, traveled path, and path efficiency;
- the six most recent fully closed one-minute candles, represented by return, range, wick geometry, close location, quote volume, and aggressive-side balance;
- five-, ten-, and twenty-minute candle-state summaries for trend efficiency, realized volatility, direction changes, volume, and pressure;
- realized displacement from T0 strike to entry reference, so an already-consumed move is explicit;
- distance from entry to recent local extremes and realized range/volatility through the cutoff;
- continuous common certified radius and same-radius bid/ask imbalance when eligible;
- explicit availability, age, continuity, radius, and provenance fields; missing depth takes a dedicated fallback route and is never encoded as zero liquidity.

Same-wall lifecycle features remain outside version one because the current process evidence is sampled rather than a complete event history. They can be added only under a separately versioned feature protocol.

The multi-scale trade and candle inputs require a continuously verified twenty-minute pre-decision history. A missing one-minute bucket or an unproven continuity boundary rejects the row as `ROLLING_TIMELINE_HISTORY`; it is never zero-filled. Trades after the planned decision cutoff cannot alter any inference feature. The entry-reference trade supplies identity and entry price only.

## Dataset And Model Structure

The dataset builder emits one row per admitted source window. Rows are grouped by source window and entry event identity. Ten-minute forward labels must be reconstructed from perpetual aggTrade evidence using the exact contract above.

To avoid letting the short local continuous-depth history block the rolling model:

1. **Rolling core:** train on all causally reconstructable M2/M3 + Path and trade rows.
2. **Depth state enhancement:** train only on rows with eligible continuous-radius evidence.
3. **Missing-depth fallback:** use the rolling core probability exactly, without invented depth values.

The first candidate family should be a shallow nonlinear tree ensemble with capped depth and minimum leaf sizes. Logistic regression and the unchanged fixed-window output are mandatory baselines. Model selection occurs only on training/prior folds.

No model is promoted merely because it beats the old fixed-window score on a different cohort.

## Split And Evaluation

Use chronological walk-forward evaluation with source-window grouping and an embargo covering the ten-minute forward label horizon at fold boundaries. All preprocessing, feature selection, calibration, thresholds, and depth-gate fitting occur within training/prior data only.

Report on identical rolling-entry events:

- Log Loss, Brier, AUC, ECE, calibration intercept/slope, reliability bins;
- directional accuracy overall and for the displayed probability threshold;
- entry-to-target return in bps;
- maximum favorable excursion and maximum adverse excursion in bps;
- time to MFE/MAE;
- share of paths that move favorably first and then reverse through entry;
- expectancy after explicitly configured fees/slippage, drawdown, turnover, and bootstrap uncertainty;
- results by direction, volatility regime, session, realized pre-entry displacement, depth eligibility, and radius bucket.

The historical comparison is labeled reconstructed validation. Only decisions recorded after artifact freeze count as Future OOS.

## Runtime And Persistence

Create a separate rolling-entry research binary and output root. Do not mutate or reuse the identity of the current fixed-window or continuous-state OOS directories.

The runtime lifecycle is:

1. wait for healthy, fresh upstream features and committed aggTrade evidence;
2. admit the source window before the causal deadline;
3. freeze features at the planned decision cutoff;
4. attach the first valid entry-reference trade;
5. infer and atomically persist the prediction before any target evidence exists;
6. register a pending entry-plus-600-second settlement;
7. settle idempotently from committed aggTrade evidence;
8. update full-cohort and selected-cohort reports without rewriting predictions.

Restarts preserve pending settlements and never synthesize missed predictions. One recorder owns one output directory. Locks are recovered only after the owner is proven dead. Ctrl-C drains the recorder and owned writers once without stopping reused market sources.

## CLI Contract

Before promotion, the CLI uses `预测多` / `预测空`, not `开多` / `开空`.

The compact display shows:

```text
预测  空 63.4%｜入场 83844.6｜目标 10:33:01
依据  滚动10分钟模型｜窗口方向偏空｜入场前已跌11.9bps｜连续半径3.98bps
风险  历史同状态 MAE P80 8.2bps｜反穿入场率31.0%
评估  Future OOS 37｜命中21｜LL 0.61｜Brier 0.21｜RESEARCH ONLY
```

If no validated risk statistics exist, the CLI says `风险证据不足`; it must not manufacture zero risk. Fixed-window probabilities may appear only as evidence, clearly labeled `窗口背景`, never as the displayed rolling probability.

## Failure And Safety Rules

- Fail closed on stale or discontinuous trade evidence, late feature freeze, source identity mismatch, missing entry reference, or late target reference.
- Preserve rejected and unavailable rows with machine-readable reasons.
- Never weaken freshness or continuity gates to increase sample count.
- Never overwrite current artifacts, predictions, settlements, or collected samples.
- No order placement, position management, leverage, or exchange account integration is added by this work.
- Promotion to paper/live status requires a separate explicit decision after representative Future OOS evidence.

## Verification

Tests must cover:

- exact 10:23 to 10:33 identity rather than 10:20 to 10:30;
- no feature timestamp after the decision cutoff;
- entry and target trade selection at boundaries and within the 2-second tolerance;
- late/missing references, flat labels, duplicates, restart recovery, and pending settlement replay;
- chronological split and embargo integrity;
- missing-depth exact fallback;
- MAE/MFE and reversal-path calculations on fixed fixtures;
- CLI wording that never converts research output into an executable instruction;
- startup/reuse/shutdown behavior and preservation of existing processes and data.

The 2026-10-12 10:23 case becomes a regression fixture: the old fixed-window label is `DOWN` at 10:30, while the new entry-plus-ten-minute label is `UP` at 10:33. The test must prove the two targets cannot share a protocol or output identity.
