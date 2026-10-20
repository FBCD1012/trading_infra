# Nonlinear joint comparison implementation plan

**Goal:** Compare original joint, probability-only calibration, existing trade enhancement, and direct raw-trade/path boosting on identical historical folds.

**Architecture:** Research-only Rust child module reuses immutable rolling split manifests and frozen joint. No live changes or replacements. Original/current-trade predictions are preserved, not refit after seeing new outcomes.

**Tech Stack:** Existing Rust ResidualTree, probability-simplex projection, SHA256 and JSON.

## Approved experiment

- Use the existing 346-window aligned dataset and four folds with 142 unique tests.
- Direct model inputs: complete joint probability, phase180/120 Path and changes,
  phase180/120 raw trade features and changes. No wall, label, future trajectory.
  Schema check found phase120 has six raw quantiles while phase180 has nine
  transformed features: log1p-transform phase120 before comparing matching six
  quantiles. First run failed closed before training; preserve its output directory.
- Projected Brier-gradient boosting in probability space: initial full joint,
  learning rate 0.1; depth 1/2; leaf minimum20 and existing shrinkage32;
  0/5/15/30 rounds chosen by validation Log Loss. No forced improvement.
- Probability-only control: monotonic affine adjustment of conditional UP
  probability; slope [0.5,1,1.5,2], offset [-0.15,-0.075,0,0.075,0.15].
  Identity always eligible. Fit on calibration, require no degradation on
  validation. Same optional calibration applied to boosted candidate.
- Each fold training/validation/calibration cutoff strictly precedes test;
  preserve flat prior and three-class metric contract for all four models.
- Save all search choices, fitted trees, feature mapping, source/model hashes,
  predictions, pooled/per-fold metrics and paired hourly-block intervals.
- Previously viewed historical data; diagnostic, not fresh OOS or trade returns.

## Implementation and verification

1. Failing tests for nonlinear learning, simplex/roundtrip, identity calibration,
   monotonicity, and feature independence from outcomes.
2. Implement child module and opt-in CLI flag using prior rolling run as input.
3. Run focused/research tests, fmt, workspace check and architecture tests.
4. Release run, independently recompute metrics, audit equal IDs and time splits.

Do not tune the grid after inspecting test outcomes. Preserve all old artifacts.
