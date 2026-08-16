# M3 v3.1 Real-Data Dry Run — 2026-08-17

## Frozen source

- Source: `/Users/dongqing/trading_system/logs/ten_minute_m2_future_oos_v2`
- Source identity: `sha256:10a4c67a8b2071ed23df0bdde6552397bcdcd268ed100e0e7b60424227d1b78a`
- M3 model: `m3_distance_shadow.v2-19e80c9e32dbdbf067bf3489`
- Frozen cutoff: `1786896000000`
- Development events: 419
- Outer OOF events: 179 across 5 folds

## Result

| Metric | Raw M3 v2 | Nested v3.1 challenger | Change |
|---|---:|---:|---:|
| Brier | 0.225377 | 0.219835 | -0.005542 |
| Log Loss | 0.642141 | 0.630392 | -0.011749 |
| ECE | 0.078391 | 0.125318 | +0.046927 |

The nested challenger improved both proper scoring rules but materially worsened
ECE. Four outer folds selected a shrunk monotone piecewise method and the last
fold selected Identity. The final full-development inner selection also chose
Identity because every fitted challenger violated at least one gate.

The largest new calibration error occurred in the 50%-60% bin: the challenger
predicted 53.61% UP on 98 events while 62.24% actually settled UP. Raw M3 v2 was
nearly aligned in that bin, predicting 54.86% UP against 54.95% actual UP on 111
events. Method-dependent bin migration therefore improved average squared and
logarithmic loss while worsening fixed-bin calibration error.

## Decision

Rejected. Blockers:

- `outer_oof_ece_worse_than_identity`
- `final_selection_is_identity`

Only `m3_calibration_v3_1_training_report.json` was written. No candidate
artifact or future-OOS ledger was created, and the existing v3 files were not
modified.

