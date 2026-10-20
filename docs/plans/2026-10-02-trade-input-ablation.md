# Trade input ablation implementation plan

**Goal:** Retrain otherwise identical nonlinear models with and without direct trade inputs to diagnose incremental contribution.

**Architecture:** Reuse the Rust nonlinear comparison trainer, frozen joint anchor, source checksums, purged splits, grid and calibration. Four input projections: anchor only, anchor+Path, anchor+trade, all. Anchor already contains M2/M3/Path information; removing direct Path is not removing Path from the anchor. Report raw and calibrated predictions separately.

**Scope:** Historical diagnostic only, not fresh OOS. Do not touch collectors, frozen artifacts, runtime, thresholds, or existing outputs. No promotion or Git operation.

1. Add failing projection tests proving trade changes cannot enter no-trade inputs, Path changes cannot enter anchor+trade inputs, and all preserves existing ordering.
2. Implement typed projections and a research CLI ablation entrypoint using the unchanged trainer; record projection identity in each saved model/report.
3. Save raw predictions for every run, verify serialization and original anchor equality as before.
4. Run focused tests, research library tests, format/check and architecture tests; build the research binary.
5. Train four variants into fresh immutable directories using the existing rolling dataset and splits. No parameter changes after seeing results.
6. Independently pair predictions by fold/window and compute pooled and fold Log Loss/AUC/Brier, paired loss changes. Retain caveats on reused tests, small folds and calibration.

Success means an auditable controlled comparison, not necessarily an improvement. New untouched future data are required for confirmation.
