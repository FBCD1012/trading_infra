# Historical dynamic enhancement implementation plan

Execution workflow: superpowers:executing-plans, with test-first verification and independent code review.

**Goal:** Run the approved probability-space dynamic enhancement comparison on the existing three-month Binance dataset, with real metrics and no live promotion.

**Architecture:** Reuse seven previously saved causal M2/M3 + Path joint folds. Fit independent trade / aggregate-range-depth / combined experts on each fold's correction_fit block, learn mixture weights on correction_select, fit optional calibration on correction_calibrate, and score the untouched-by-this-fit test block. Historical base artifacts are walk-forward algorithm reconstructions, not today's frozen live artifact. Aggregate depth is never called same-wall lifecycle.

**Tech Stack:** Rust; existing probability-space boosting Model, DynamicGate, archive checksum reader, probability metrics, atomic output.

## Scope and acceptance

- Existing design was approved by the user's “操作一波”; no fixed 50% production weight. Fixed 50% exists only as a benchmark.
- Reuse current feature branch because required uncommitted research modules are here; do not reset, migrate, commit, merge, push, restart, or promote.
- Preserve all source data. Create a new immutable result directory. Record source/code/binary SHA, arguments, protocol, per-fold fitted models and per-window predictions.
- Use all seven test folds (4,674 windows if integrity checks pass); 9,273 source windows include base training and cannot all be test observations.
- Check source hashes, raw-row joins, labels, trade-vector alignment, selected-through times, partition identities, and strict label-end-before-next-stage boundaries.
- Extract prior-only bookDepth snapshots at T0, T0+120s, T0+180s, max age 60s; store exact observation times. Missing or invalid evidence returns the original probability, not zeros. Preserve future-availability caveat.
- Reuse cached depth. Any missing archive remains explicit (or is downloaded from the same public source with checksum, without REST API calls); never omit its test window.
- Fixed hyperparameters before running: probability trees depth 2 / 40 rounds / min leaf 30; gate depth 1 / min leaf 40 / regularization .01. No test-driven tuning.
- Report Log Loss, AUC, Brier, ECE, calibration slope/intercept, reliability bins, confidence bands, correction/harm counts, weight distribution, per-date/fold results, and day-cluster paired loss intervals. Historical reuse is exploratory, not virgin OOS; retain known full-trajectory population selection caveat.

## Tasks

1. Add focused failing tests for depth as-of (future exclusion), age/missing/invalid snapshots, causal stage validation, no-evidence exact fallback, and test-label independence of fitted artifacts.
2. Add only a research module and offline CLI. Reuse the existing expert/gate, verify source provenance, and assemble conditional features without label leakage.
3. Run tests, build the new CLI, execute all folds; save failures as evidence if blocked. No collector changes.
4. Independently recalculate metrics and source joins from saved predictions; run affected regression tests and workspace check. Extend the existing report with actual history results, keeping lifecycle work explicitly incomplete.

## Deliverable boundary

This experiment answers whether observed trades and aggregate liquidity can help the original joint algorithm with data-learned weights. It does not prove wall absorption, participant intent, profitability, or live deployment readiness. No trained candidate is published automatically.

## Execution outcome — 2026-10-05

- Tasks 1–4 completed within this historical experiment's scope. Actual Rust run: `artifacts/research/historical_dynamic_enhancement_20261005_v2`.
- Seven folds, 21 fitted expert/gate/calibration families, 4,674 distinct test windows across 47 UTC dates. All 62 required depth archives verified; 14 newly downloaded archives are confined to the new output directory.
- Initial v1 run failed on trade-vector alignment before fitting. The actual source order is phase180, phase120, then difference. Added a failing regression, corrected the adapter and gate indices, and preserved v1 failure evidence.
- 40 focused/regression tests passed; release build, `cargo check --workspace --all-targets -j 2`, three new Rust files' format checks, and independent 13-variant/7-fold metric audit passed. Full workspace runtime tests were not run.
- Base Log Loss 0.598613; dynamic trade 0.594445, dynamic aggregate depth 0.595458, combined 0.594362. Fixed-50 benchmarks score lower Loss than the learned gates in this sample; extra calibration worsens all three dynamic families. No claim of proven superior Alpha.
- Same-wall lifecycle training remains incomplete, as does live Future OOS. Existing frozen artifact SHA remained unchanged. No collector, live model, Git integration, or source-data deletion action was taken.
