# Rolling Joint + Kline Fusion Design

## Objective

Build a historical research model that combines the existing three-month M2/M3 + Path joint
feature family with causal multi-scale Binance USD-M BTCUSDT one-minute candle state, and predicts
the first verified perpetual-futures aggregate trade at actual entry time plus ten minutes.

This is not merely an OOS filter. The workflow has two distinct products:

1. chronological walk-forward evidence used to judge generalization; and
2. a final research candidate refitted on all eligible historical rows after evaluation.

The final candidate remains non-actionable and cannot replace a live model automatically.

## Frozen Inputs

- Binance Vision USD-M BTCUSDT daily `aggTrades` and `1m` kline archives for 2026-07-01 through
  2026-09-30, including each archive's official checksum.
- Existing immutable raw joint source:
  `artifacts/research/three_month_raw_trade_v1_20261002`, containing 9,273 accepted windows from
  13,248 possible ten-minute windows.
- Existing causal joint retraining protocol and seven date folds from
  `artifacts/research/three_month_current_joint_20261002_v1`.

The 121-row Log Loss 0.5461 / Brier 0.1822 result is a later local trade-enhancement cohort. It is
retained as evidence but is not treated as the three-month joint model's population metric.

## Timing Contract

- Candidate window: the existing ten-minute UTC window identity.
- Feature cutoff: `window_start + 181 seconds`.
- Entry: first verified aggregate execution at or after the cutoff, no more than two seconds late.
- Target: first verified aggregate execution at or after `entry_event_time + 600 seconds`, no more
  than two seconds late.
- Features may use only trades and candles closed at or before the feature cutoff.
- Training labels must end at least ten minutes before the next test fold begins.
- Flat outcomes remain recorded but are excluded from binary probability metrics.

## Feature Families

### Joint block

Reuse the source-bound M2 and M3 feature vectors and Path excursion/context fields already produced
by the three-month raw reconstruction. Do not use settlement values or later path points as inference
features. Train this block against the new entry-plus-ten-minute label.

### Kline block

Read complete official 1m OHLCV rows, including trade count, quote volume, taker-buy base volume,
and taker-buy quote volume. At the cutoff construct:

- six individually closed 1m candles: return, range, body, upper/lower wick, close location,
  log quote volume, trade count, and taker-buy ratio;
- 5/10/20/30/60-minute state: return, high-low range, realized volatility, path efficiency,
  direction-change ratio, volume, trade count, taker imbalance, and distance from range extremes;
- availability and coverage are strict; incomplete candles reject the row rather than zero-fill it.

### Compared models

Train on identical rows and labels:

1. `joint_only`: M2/M3 + Path block;
2. `kline_only`: complete causal Kline block;
3. `joint_kline`: concatenated joint and Kline blocks.

All preprocessing and model selection are fitted independently inside each training fold.

## Evaluation And Final Refit

Use the seven existing chronological test weeks and a ten-minute embargo. Report Log Loss, Brier,
AUC, ECE, accuracy, probability bands, high-confidence error, daily/fold stability, MFE/MAE, and
the rate of favorable movement followed by a cross back through entry. All three models use the
same accepted rows.

After the walk-forward report is frozen, refit each model once on all eligible rows. Publish the
`joint_kline` final research candidate only if its schema and source hashes verify; publication does
not mean promotion. Its report must display both walk-forward metrics and clearly separate full-fit
training diagnostics.

## Artifact And Failure Rules

- Publish to a new immutable directory through staging and atomic rename.
- Persist protocol, dataset summary, source checksums, fold models, predictions, metrics, final-fit
  models, and verification hashes.
- Never overwrite the existing joint, continuous-gate, rolling-entry, or live OOS artifacts.
- Missing archive, checksum mismatch, sequence gap, incomplete Kline history, late entry/target, or
  split leakage rejects data or aborts the run with an explicit reason.
- No runtime process is stopped or restarted, and no model is promoted by this task.

## Verification

- Unit tests prove Kline cutoff causality, complete-window requirements, feature ordering, label
  identity, embargo enforcement, paired cohorts, final-refit cutoff, deterministic fitting, and
  immutable artifact verification.
- Run focused research tests, compile the new binary, execute the full three-month workflow, rerun
  the independent artifact auditor, and inspect per-fold/probability-band results before reporting.
