# Ten-Minute M4 Unified Probability Model Implementation Plan

> **For Claude:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task.

**Goal:** Build one isolated research-only M4 model that learns M2/M3 phase interactions from real fixed-boundary labels and is accepted only when a sealed chronological holdout improves probability quality without worsening calibration.

**Architecture:** Add a new `research::ten_minute_m4` module that snapshots the existing M2 sources, transforms the corrected M2 dataset into event-weighted phase-aware rows, fits a regularized logistic model with expanding chronological selection, and evaluates it once against frozen M2/M3/v3 matched baselines. A standalone `ten-minute-m4` CLI writes only new versioned artifacts and never changes the existing three-model runtime.

**Tech Stack:** Rust 2024, serde/serde_json, sha2, clap, anyhow, existing ten-minute M2 dataset/model/calibration primitives, durable atomic JSON storage.

---

## Task 1: M4 dataset and feature contract

**Files:**

- Create: `src/research/ten_minute_m4/mod.rs`
- Create: `src/research/ten_minute_m4/dataset.rs`
- Modify: `src/research/mod.rs`
- Create: `tests/ten_minute_m4_dataset.rs`

**Steps:**

1. Write failing fixtures for M2-only, M3-only, and paired events. Assert every event's row weights sum to one; M2/M3 interactions are exact; missing momentum uses an explicit indicator; conflicting labels fail; identical duplicates are idempotent.
2. Run `cargo test --test ten_minute_m4_dataset -- --nocapture`; expect missing-module failure.
3. Add versioned `M4Dataset`, `M4SourceProvenance`, and `M4DatasetRow` types. Freeze this feature order:

   ```text
   z_remaining
   price_change_60s_bps
   phase_is_m3
   z_x_phase_is_m3
   momentum_x_phase_is_m3
   momentum_missing
   ```

4. Transform only eligible `M2DatasetRow` values. Sort by target/event/phase, validate finite causal rows and one label/target per event, assign `0.5 + 0.5` or `1.0` event weights, and hash canonical content with the hash field blank.
5. Run `cargo fmt --all && cargo test --test ten_minute_m4_dataset`; expect PASS.
6. Commit: `feat: add isolated M4 dataset contract`.

## Task 2: Immutable source snapshot workflow

**Files:**

- Create: `src/research/ten_minute_m4/artifact.rs`
- Modify: `src/research/ten_minute_m4/{mod.rs,dataset.rs}`
- Modify: `tests/ten_minute_m4_dataset.rs`

**Steps:**

1. Write failing tests that require copied sources under `m4_source_snapshot/`, byte length and SHA-256 provenance, deterministic identities, non-empty-output rejection, source-mutation detection, read-only inputs, and atomic `m4_dataset.json` persistence.
2. Run `cargo test --test ten_minute_m4_dataset snapshot -- --nocapture`; expect missing-workflow failure.
3. Implement:

   ```rust
   pub fn build_m4_dataset_from_sources(
       markouts: &Path,
       microstructure: &Path,
       output_dir: &Path,
       config: &M4DatasetConfig,
   ) -> anyhow::Result<M4Dataset>
   ```

4. Hash source, copy to explicit snapshot names, hash source and copy again, require equality, run corrected `build_m2_dataset` on the copies, transform to M4, and durably persist. Never create a report or candidate after an incomplete snapshot.
5. Run formatting, the full dataset test, and `git diff --check`; expect PASS.
6. Commit: `feat: freeze immutable M4 source dataset`.

## Task 3: Weighted phase-aware model

**Files:**

- Create: `src/research/ten_minute_m4/model.rs`
- Modify: `src/research/ten_minute_m4/mod.rs`
- Create: `tests/ten_minute_m4_model.rs`

**Steps:**

1. Write failing synthetic tests proving phase interactions are learned, event-weight-preserving duplication leaves coefficients unchanged, normalization uses training only, inference is deterministic/finite/causal, and artifact hashes bind schema, features, parameters, L2, cutoff, and dataset identity.
2. Run `cargo test --test ten_minute_m4_model -- --nocapture`; expect missing-model failure.
3. Add `M4ProbabilityModel`, `M4FitConfig`, `fit_m4_model`, `predict_m4_probability`, and validation. Use weighted means/scales plus deterministic Newton/IRLS logistic fitting; apply L2 only to non-intercept coefficients.
4. Reject non-finite values, invalid weights, singular bounded updates, non-prior inference, vector-width mismatch, and any `actionable=true` artifact.
5. Run formatting and model tests; expect PASS.
6. Commit: `feat: fit phase-aware M4 probability model`.

## Task 4: Chronological selection and sealed holdout

**Files:**

- Create: `src/research/ten_minute_m4/training.rs`
- Create: `src/research/ten_minute_m4/metrics.rs`
- Modify: `src/research/ten_minute_m4/mod.rs`
- Create: `tests/ten_minute_m4_training.rs`

**Steps:**

1. Write failing tests with at least 360 paired events. Assert the latest 120 event IDs are holdout-only; folds preserve whole events; every training label settles before validation observation; and changing holdout labels cannot alter selected L2, development coefficients, normalization, or model hash.
2. Add hand-calculated tests for event-weighted Brier, Log Loss, ECE, calibration line, high-confidence error, weighted AUC, phase slices, and reliability-bin weight totals.
3. Run `cargo test --test ten_minute_m4_training chronological -- --nocapture`; expect missing APIs.
4. Add `M4TrainingConfig`, `M4ChronologicalSplit`, and `M4WalkForwardFold`. Reserve latest configured events, apply one-event embargoes, and select L2 from `[0.001, 0.003, 0.01, 0.03, 0.1, 0.3]` by development OOF Log Loss, then Brier, then fixed order.
5. Implement local weighted metrics rather than reusing unweighted M2 metrics. Return overall, M2, and M3 diagnostics plus ten reliability bins.
6. Run formatting, tests, and diff checks; expect PASS.
7. Commit: `feat: select M4 on chronological development data`.

## Task 5: Matched baselines, gates, and artifacts

**Files:**

- Create: `src/research/ten_minute_m4/baseline.rs`
- Create: `src/research/ten_minute_m4/report.rs`
- Modify: `src/research/ten_minute_m4/{mod.rs,training.rs}`
- Modify: `tests/ten_minute_m4_training.rs`
- Create: `tests/ten_minute_m4_artifact.rs`

**Steps:**

1. Write failing tests showing M2 rows use only M2 baselines, M3 rows use only raw M3 and v3, v3 is absent from M4 features/targets, and all predictions share identical holdout keys.
2. Write gate tests: better Brier/Log Loss with worse ECE rejects; phase Brier regression above `0.005` rejects; every calibration, confidence, session, and volatility failure has a stable blocker.
3. Run the two focused tests; expect missing baseline/report APIs.
4. Require explicit frozen v2 model directory and v3 artifact. Validate hashes, candidate types, source identity, and cutoffs. Freeze the primary baseline before evaluation: M2-Z on M2 rows and raw M3-v2 on M3 rows. Report M2+momentum and v3 only as secondary benchmarks.
5. Implement blockers:

   ```text
   holdout_brier_not_better_than_primary
   holdout_log_loss_not_better_than_primary
   holdout_ece_worse_than_primary
   m2_phase_brier_regression_gt_0_005
   m3_phase_brier_regression_gt_0_005
   calibration_intercept_out_of_range
   calibration_slope_out_of_range
   high_confidence_events_lt_50
   high_confidence_error_rate_gt_0_20
   session_coverage_lt_2
   volatility_coverage_lt_2
   ```

6. Always persist `m4_training_report.json` and `m4_reliability_bins.json` after a completed fit. Persist `m4_candidate.json` only with zero blockers. Reject collisions and permanently enforce `actionable=false`.
7. Run formatting and focused tests; expect PASS.
8. Commit: `feat: gate M4 against matched frozen baselines`.

## Task 6: Standalone CLI

**Files:**

- Modify: `src/main/{cli.rs,dispatch.rs,tests.rs}`
- Modify: `src/main.rs`
- Create: `tests/ten_minute_m4_cli.rs`

**Steps:**

1. Write failing parser and executable tests for:

   ```bash
   trading_system ten-minute-m4 train \
     --markouts <path> \
     --microstructure <path> \
     --m2-models-dir <path> \
     --v3-candidate <path> \
     --output-dir <fresh-path> \
     --holdout-events 120

   trading_system ten-minute-m4 status --output-dir <path>
   ```

2. Require output text to include development/holdout counts, selected L2, matched M4/baseline Brier/Log Loss/ECE, phase regressions, blockers, paths, and `研究专用 · 不可执行`. Require status to be read-only.
3. Run binary and integration tests; expect absent-command failures.
4. Implement thin `TenMinuteM4Command::{Train,Status}` adapters. Do not add a launcher, update loop, live shadow, dashboard, or strategy integration.
5. Run formatting, parser, integration, and diff checks; expect PASS.
6. Commit: `feat: expose isolated M4 research CLI`.

## Task 7: Real-data dry run and verification

**Files:**

- Create: `docs/research/2026-08-17-ten-minute-m4-real-data-dry-run.md`
- Runtime-only: `artifacts/research_runs/ten_minute_m4_<timestamp>/`

**Steps:**

1. Run current real sources into a fresh timestamped directory with explicit frozen baseline paths. Do not initialize future OOS or write current runtime directories.
2. Record source hashes, raw/eligible/event/phase counts, coverage, split clocks, L2, coefficients, overall/phase/baseline metrics, reliability bins, confidence errors, blockers, and candidate existence. Do not weaken a gate after seeing results.
3. Run focused verification:

   ```bash
   cargo fmt --check
   cargo test --test ten_minute_m4_dataset \
     --test ten_minute_m4_model \
     --test ten_minute_m4_training \
     --test ten_minute_m4_artifact \
     --test ten_minute_m4_cli \
     --test ten_minute_m2_dataset \
     --test ten_minute_m2_model \
     --test ten_minute_m2_training \
     --test ten_minute_m3_v3_calibration
   ```

4. Run `cargo test --all-targets --all-features`, `git diff --check`, and `git status --short`. If local listener tests are sandbox-blocked, rerun the unchanged suite with approved local test permission and record both observations.
5. Commit the evidence document as `docs: record M4 real-data dry run`.
6. Do not merge, promote, or attach M4 to runtime automatically.

