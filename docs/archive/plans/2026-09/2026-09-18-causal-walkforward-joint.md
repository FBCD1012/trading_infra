# Causal Walk-Forward Joint Research Implementation Plan

**Goal:** Produce causally valid out-of-fold M2/M3/Path inputs from verified Binance archives, then compare fusion candidates without touching the live model.

**Architecture:** Infra keeps verified bounded archive I/O. Research reconstructs raw historical windows independently of frozen model cutoffs, serializes immutable source-bound datasets, and uses time-ordered embargoed folds to train all base models on past-only data. Fusion evaluation uses only OOF evidence and a later untouched test segment.

**Tech Stack:** Rust, existing trading-core prefix features, trading-infra historical_data cache, trading-research model fitters and metrics.

---

### Task 1: Raw reconstructed windows and causal split contract

**Files:** `crates/trading-research/src/historical_joint_replay.rs`, `crates/trading-research/src/historical_walkforward.rs`, `crates/trading-research/src/lib.rs`.

1. Write failing tests for raw window identity, full post-180 trajectory labels, T0/settlement freshness and future-trade noninterference.
2. Extract the existing archive reconstruction into a reusable reader/exporter without changing frozen replay results.
3. Write failing tests for chronological folds, 600-second embargo, prediction strictly after all train target settlement times, and no fold overlap.
4. Implement the minimum split contract; preserve rejected rows and source SHA.

### Task 2: Past-only base fitting

**Files:** `crates/trading-research/src/historical_walkforward.rs`, existing M2/M3 and Path research fitters.

1. Test that a future label or observation mutation cannot affect an earlier fold model/prediction.
2. Refit M2/M3 using previous-fold phase data and previous-only M0 anchors; reject missing or insufficient anchor history.
3. Refit all Path heads using previous-fold residual-path labels, with training cutoff bound into each prediction record.
4. Emit OOF evidence only when every constituent cutoff is prior to its prediction window.

### Task 3: Fusion experiment

**Files:** new research-only trainer/bin and report contract.

1. Train candidates only on OOF evidence: M3 baseline, no-path, constrained path correction, and a shallow non-logit tree with/without path.
2. Time split training, selection, calibration, and untouched test; prevent test peeking and overlapping label windows.
3. Report paired Log Loss, Brier, AUC, ECE, per-day outcomes, refusal counts, calibration bins, and provenance.
4. No automatic promotion or live execution.

### Task 4: Archive expansion and validation

1. Estimate archive size/disk budget; download in bounded daily batches via the existing cache manager only after cache and checksum checks.
2. Run smoke on cached Sep16–17, then extend chronologically to three months. Do not present the two-day smoke as a trained new model.
3. Verify focused tests, architecture, format, release research build, source checksums, same-event comparisons, immutable output, and unchanged live model SHA.

No commit, merge, push, live restart, or deletion is implied by this experiment. Existing dirty workspace data belongs to the user.
