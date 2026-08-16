# Ten-Minute M3 v3 Calibration Real-Data Dry Run

## Scope

This run used the existing sealed M2/M3 v2 future-OOS state read-only and wrote
the candidate and future ledger to new isolated directories. It did not modify
the v2 model, v2 future events, live shadow output, or any execution path.

## Source Identity

- Source directory: `/Users/dongqing/trading_system/logs/ten_minute_m2_future_oos_v2`
- Source identity: `sha256:10a4c67a8b2071ed23df0bdde6552397bcdcd268ed100e0e7b60424227d1b78a`
- Source state file SHA-256: `e634fcde1f53c175c16f0a247a3e1d8b9f1be19cb6bea90725b862199aef80ef`
- Source model: `m3_distance_shadow.v2-19e80c9e32dbdbf067bf3489`
- M3 development events: 415 (210 UP, 205 DOWN)
- Event range: 2026-08-13 13:50:00 through 2026-08-16 23:20:00 Asia/Shanghai
- Session coverage: Asia 133, EU 171, US 111
- Volatility coverage: low 384, medium 29, high 2
- Frozen v3 development cutoff: `1786893600000` (2026-08-16 23:20:00 Asia/Shanghai)

## Chronological OOF Result

The expanding evaluation used 80 initial training events, 40-event validation
folds, 335 OOF events, and 9 folds. Every validation target was strictly later
than its fold's training targets.

| Metric | Raw M3-v2 | Calibrated M3-v3 | Change |
|---|---:|---:|---:|
| Brier | 0.212930762 | 0.210892328 | +0.002038433 improvement |
| Log Loss | 0.613747021 | 0.610104108 | +0.003642913 improvement |
| AUC | 0.757574137 | 0.750855432 | -0.006718705 |
| ECE | 0.068376381 | 0.084758950 | -0.016382569 deterioration |
| Calibration intercept | -0.322203839 | 0.087398564 | closer to zero |
| Calibration slope | 1.815593812 | 1.762321214 | improved but outside release gate |
| High-confidence events | 58 | 61 | +3 |
| High-confidence wrong rate | 15.52% | 13.11% | -2.41 percentage points |

Both required candidate-acceptance losses improved, so the candidate was
accepted for new future-OOS collection. This is not research validation. ECE
worsened and the OOF calibration slope remains outside `[0.8, 1.2]`; the
formal future gate will reject the model unless fresh paired evidence repairs
those defects.

The combined OOF AUC can change because every validation fold uses a calibrator
fit only on its own prior history. Each individual fold transform is monotone,
but fold-specific scales can change ranking across folds.

## Frozen Candidate

- Candidate directory: `/Users/dongqing/trading_system/artifacts/research_runs/m3_v3_calibration_20260816_2320`
- Artifact hash: `sha256:70b05a43eec75427dec76dae3e5cf5033924c0cf8ee22e9953b54f57e85e9fd0`
- Final intercept: `-0.24038576344123755`
- Final slope: `1.3651330876703194`
- Input probability clip: `0.000001`
- `actionable=false`

## New Future-OOS Ledger

- Directory: `/Users/dongqing/trading_system/logs/ten_minute_m3_v3_future_oos_20260816_2320`
- First update: 0 admitted events
- Reason: no source settlement is strictly later than the frozen development cutoff
- Initial checkpoint: 200 new paired events
- Formal research gate: 1,000 new paired events plus all probability-quality,
  confidence-interval, calibration, confidence, session, volatility, and slice gates
- `actionable=false`

## Verification

- `cargo fmt --check`: passed
- Focused M2/M3 and CLI regression: 18 tests passed
- `cargo test --all-targets --all-features`: passed; no test failures
- Strict repository-wide Clippy: blocked by 93 pre-existing warnings across
  unrelated modules. No unrelated lint cleanup was included in this branch.

## Interpretation

The real data supports starting the isolated v3 future comparison because the
two proper scoring rules improved under chronological OOF. The evidence does
not yet support replacing M3-v2 or emitting a tradable probability. The new
ledger must accumulate post-cutoff paired settlements before any release
decision.
