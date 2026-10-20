# Joint Microstructure Rebuild Implementation Plan

> **For Claude:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task.

**Goal:** Rebuild the final nonlinear fusion layer from M2/M3/Path outputs and contemporaneous trade/Wall features, measuring whether it repairs errors of the frozen September 17 interactive joint.

**Architecture:** Keep base artifacts and the old joint immutable. Train a separate research-only probability estimator for the same phase-180, original-window T0+600 settlement target. New fusion is not constrained to preserve the old joint prediction or its direction; the old joint remains a paired comparator. No changes to live collectors, runtime, gates, launch defaults, or existing artifacts.

**Tech Stack:** Rust trading-research, existing JointSample and frozen inference, deterministic shallow boosted trees, serde JSON artifacts, independent report audit.

## Approved design and evidence

- Inputs: p2, p3, as-of Path outputs, recorded trade features, recorded Wall features. Path outcomes after the decision are labels only, never inputs.
- Old preserved_joint_enhancement.rs feeds compressed expert probabilities into a residual tree; corrected() caps each correction component at 0.1. Do not inherit that restriction into the rebuilt estimator.
- nonlinear_joint_comparison.rs::inputs currently includes Path and raw_expert(..., false), not direct Wall features. It is not the requested full-input experiment.
- Target remains direction relative to the original window strike at T0+600, evaluated at phase 180. Rolling decision+600 training is a separate experiment and must not be reused as evidence for this target.
- Primary candidate: regularized shallow gradient-boosted trees. Nonlinearity must arise from learned feature splits/interactions, not a fixed additive logit fusion. Define the probability link/objective explicitly; do not mislabel mathematical log-loss internals as the old linear fusion algorithm.
- No promise of improvement, no deployment authorization, no new live OOS claim.

## Task 1: Source and identity ledger

**Files:** Create `crates/trading-research/src/joint_microstructure_rebuild/data.rs`; reuse `microstructure_joint_data.rs` readers; create an immutable manifest under a new `artifacts/research/joint_microstructure_rebuild_*` run directory.

1. Write failing tests for mismatched target/phase, duplicate windows, future-trained base output, future Wall snapshot, and missing Wall evidence.
2. Run `cargo test -p trading-research --lib joint_microstructure_rebuild::data` and confirm the intended failure.
3. Inventory ALL relevant current local observations/settlements, archived evidence, existing datasets, and public-history caches. Report source rows, matched rows, exclusions with reasons, distinct windows/days, date coverage, and provenance tiers. Do not silently reuse only the old 56-window test slice.
4. Reuse valid archived data where provenance is sufficient. Public aggTrade cannot manufacture historical order-book Wall features. Separate trade-only coverage from full joint coverage; never fill missing Wall with zeros and call it observed.
5. Verify prediction availability including receipt/persistence where recorded. Event-time-only reconstruction remains explicitly historical, not proven online availability.
6. Record artifact/file SHA, base training and selection cutoffs, schema, label definition and feature names. Reject overlap with any base training/selection interval; earlier periods require explicit time-ordered crossfit base artifacts, kept separate from the exact frozen-model comparison.
7. Rerun tests; preserve all existing datasets and unfinished rolling adapter work.

## Task 2: Feature contract and paired splits

**Files:** Create `joint_microstructure_rebuild/features.rs` and `splits.rs`.

1. Write failing tests proving full-input features change when Wall changes; trade-only and base-only inputs do not. Reject dimension/order mismatch and nonfinite values. Future-label mutation must not change features.
2. Implement named features from p2/p3, Path outputs and valid phase-to-phase changes, raw recorded trade and Wall measurements. Treat unknown measurements explicitly, never fabricate history.
3. Group by original window and event identity; purge any training label interval overlapping the next evaluation boundary. Fit transforms on training only. Preserve chronological train, tuning, calibration, and holdout partitions.
4. Test no overlap, reproducibility and cutoff equality boundaries. A previously inspected tail stays development evaluation; only genuinely untouched evidence can be named holdout.
5. Publish counts BEFORE training so insufficient full-input coverage is visible rather than hidden by automatic filtering.

## Task 3: Nonlinear probability estimator

**Files:** Create `joint_microstructure_rebuild/model.rs`.

1. Write failing deterministic tests: conditional interaction fixture, valid probability simplex, save/load equality, invalid feature rejection, and ability to disagree materially with old p0 (no inherited +/-0.1 total correction cap).
2. Implement regularized shallow boosting with an explicitly documented objective, probability mapping, train-only initial prior, shrinkage, depth/min-leaf limits and early stopping on tuning data only. Prefer auditing/reusing suitable existing Rust primitives over a duplicate tree engine.
3. Preregister a small hyperparameter grid before final evaluation. Include a constant prior and a non-enhanced rebuilt estimator as controls.
4. Run `cargo test -p trading-research --lib joint_microstructure_rebuild::model`. Synthetic interaction success verifies model capacity, not market alpha.

## Task 4: Training runner and independent calibration

**Files:** Create `joint_microstructure_rebuild.rs`, `joint_microstructure_rebuild/runner.rs`, `bin/train_joint_microstructure_rebuild.rs`; register module in `lib.rs`.

1. Write failing integration tests for all five variants sharing identical eligible full-input test windows, frozen reference hash unchanged, wrong-target rejection and immutable output directory.
2. Fit five comparisons: original frozen joint; rebuilt p2/p3/Path; rebuilt + trade; rebuilt + Wall; rebuilt + both. A broader trade-only population is a separately labeled secondary evaluation.
3. Fit calibration on its own chronological segment, report raw and calibrated metrics, never choose the winning pipeline from final test scores. Define flat handling explicitly and report exclusions/coverage; never compare binary Brier with three-class sum without labeling.
4. Add --input, --frozen-joint, --output, --seed and protocol/manifest validation. Initialize existing observability; no live process changes.
5. Run focused tests and CLI argument tests. Snapshot all source hashes and training settings into artifacts.

## Task 5: Error repair analysis and report

**Files:** Create `joint_microstructure_rebuild/report.rs`; create `scripts/audit_joint_microstructure_rebuild.mjs`.

1. Test independent recomputation of Log Loss, AUC (including single-class undefined handling), Brier, ECE, counts and paired probability differences.
2. Report five variants on identical rows, window/day/cluster counts, temporal stability and overlap-aware uncertainty. ECE bins fixed in advance.
3. Preregister high-confidence threshold using training/tuning policy. Report old-wrong/new-right AND old-right/new-wrong counts, confidence changes and loss changes; do not select the evaluation population based solely on old test mistakes.
4. Condition error diagnostics on trade-pressure/price-response and Wall persistence/refill/retreat only when these fields exist with as-of evidence. Exploratory subgroups remain exploratory and show support counts.
5. Publish `future_oos:false`, `actionable:false`, release blockers, data limitations and whether results support improvement. Do not infer causation from feature importance.

## Task 6: Verification and execution checkpoint

1. Work in the existing isolated research worktree after checking ownership/status; preserve the unfinished rolling_entry/local.rs work rather than folding it into this model.
2. Run focused tests, `cargo fmt --all --check`, `cargo check --workspace --all-targets`, `cargo test -p trading-research`, architecture tests, and independent prediction audit. Report pre-existing unrelated failures separately; never claim a full pass while ignoring them.
3. Train only after Task 1/2 counts and causal contracts pass. Keep normal live collection untouched; avoid concurrent heavy workloads if they impact it.
4. Review code and evidence before considering any integration. Merge, push and live promotion require separate user authorization.

## Execution handoff

Design approved in this conversation. Implementation not yet started for this rebuilt model. Recommended execution is staged work in this session: source ledger first, then features/tests, estimator and paired evaluation. Delegated execution or a separate session is optional and requires the user's choice. No automatic commit of unrelated work.

### First implementation checkpoint

The `joint-wall-trade-rebuild` isolated worktree now contains source inventory, initial contract checks, direct 131-field projection and purged chronological split primitives. The new source ledger is `artifacts/research/joint_microstructure_rebuild_20261003_intake_v1/source_ledger.json`. Initial discovery found 817 paired snapshot candidate windows, not 817 proven training rows. Data lineage/quality joins and label reconstruction remain before fitting. The nonlinear estimator and evaluation runner are not implemented yet. Earlier unfinished rolling work is preserved in its original worktree.
