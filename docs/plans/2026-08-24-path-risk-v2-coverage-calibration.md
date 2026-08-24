# Path Risk V2 Coverage Calibration Implementation Plan

> **For Claude:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task.

**Goal:** Add leakage-safe path-quantile coverage auditing, volatility-regime conformal calibration, and an isolated Future OOS lifecycle for Path Risk V2.

**Architecture:** Extend the model-neutral V2 research module with deterministic coverage metrics, training-only regime boundaries, and selection-only residual corrections. Integrate the candidate into the existing historical pretraining command without changing existing artifact schemas, then add a separate OOS recorder that freezes the accepted research artifact and never fits online.

**Tech Stack:** Rust, serde JSON/CSV, existing atomic storage infrastructure, clap CLI, deterministic moving-block bootstrap, Cargo integration tests.

---

### Task 1: Coverage metric primitives

**Files:**
- Create: `crates/trading-research/src/ten_minute_path_risk_v2/coverage.rs`
- Modify: `crates/trading-research/src/ten_minute_path_risk_v2/mod.rs`
- Create: `tests/ten_minute_path_risk_v2_coverage.rs`

**Step 1: Write the failing tests**

Add hand-calculated tests for empirical coverage, coverage error, pinball, interval width, exceedance rate, mean/P90/P95 tail shortfall, and a deterministic day-block bootstrap interval. Include invalid lengths, non-finite values, invalid quantiles, and empty input.

**Step 2: Run the tests to verify RED**

Run: `CARGO_INCREMENTAL=0 cargo test --test ten_minute_path_risk_v2_coverage`

Expected: compilation fails because the coverage API does not exist.

**Step 3: Implement the minimum metric API**

Create serializable `PathQuantileCoverageMetricsV1` and `CoverageIntervalV1`. Implement metrics over `(window_start_ms, actual, prediction)` rows. Bootstrap complete UTC-day blocks with a fixed xorshift seed and percentile endpoints; never resample individual phase rows independently.

**Step 4: Run focused tests**

Run: `CARGO_INCREMENTAL=0 cargo test --test ten_minute_path_risk_v2_coverage`

Expected: all tests pass.

**Step 5: Commit**

```bash
git add crates/trading-research/src/ten_minute_path_risk_v2/coverage.rs crates/trading-research/src/ten_minute_path_risk_v2/mod.rs tests/ten_minute_path_risk_v2_coverage.rs
git commit -m "feat: audit Path Risk V2 quantile coverage"
```

### Task 2: Training-only volatility regimes

**Files:**
- Create: `crates/trading-research/src/ten_minute_path_risk_v2/regime.rs`
- Modify: `crates/trading-research/src/ten_minute_path_risk_v2/mod.rs`
- Create: `tests/ten_minute_path_risk_v2_regime.rs`

**Step 1: Write the failing tests**

Build synthetic M2/M3 rows with known predicted scales. Assert separate 33%/67% boundaries, low/medium/high assignment, minimum ordering, deterministic ties, and that changing selection/holdout rows cannot alter boundaries.

**Step 2: Run RED**

Run: `CARGO_INCREMENTAL=0 cargo test --test ten_minute_path_risk_v2_regime`

Expected: missing regime API.

**Step 3: Implement frozen regimes**

Add `VolatilityRegimeV1`, `PhaseVolatilityRegimeBoundariesV1`, `fit_phase_regime_boundaries`, and `classify_phase_regime`. Accept only the already-selected scale model plus training-window IDs; persist boundary source counts and `actionable=false`.

**Step 4: Run focused tests and commit**

```bash
CARGO_INCREMENTAL=0 cargo test --test ten_minute_path_risk_v2_regime
git add crates/trading-research/src/ten_minute_path_risk_v2/regime.rs crates/trading-research/src/ten_minute_path_risk_v2/mod.rs tests/ten_minute_path_risk_v2_regime.rs
git commit -m "feat: freeze Path Risk V2 volatility regimes"
```

### Task 3: Selection-only conformal correction

**Files:**
- Create: `crates/trading-research/src/ten_minute_path_risk_v2/calibration.rs`
- Modify: `crates/trading-research/src/ten_minute_path_risk_v2/mod.rs`
- Create: `tests/ten_minute_path_risk_v2_calibration.rs`

**Step 1: Write the failing tests**

Assert correction equals the empirical target quantile of `actual - raw`, state corrections shrink toward the phase-global correction by `n/(n+200)`, output is non-negative and non-crossing, and holdout-label mutation cannot change the artifact.

**Step 2: Run RED**

Run: `CARGO_INCREMENTAL=0 cargo test --test ten_minute_path_risk_v2_calibration`

Expected: missing calibration API.

**Step 3: Implement conformal artifact and inference**

Add serializable per-phase/per-side/per-quantile global and regime corrections, sample counts, shrink weights, and frozen regime boundaries. Apply a zero lower bound to high-vol P95 corrections so the outer tail cannot narrow. Provide one inference function returning raw and calibrated P50/P80/P95 after non-negative monotonic projection.

**Step 4: Run focused tests and commit**

```bash
CARGO_INCREMENTAL=0 cargo test --test ten_minute_path_risk_v2_calibration
git add crates/trading-research/src/ten_minute_path_risk_v2/calibration.rs crates/trading-research/src/ten_minute_path_risk_v2/mod.rs tests/ten_minute_path_risk_v2_calibration.rs
git commit -m "feat: calibrate Path Risk V2 by volatility regime"
```

### Task 4: Integrate calibration and historical release gates

**Files:**
- Modify: `crates/trading-research/src/ten_minute_path_risk_v2/volatility_head.rs`
- Modify: `crates/trading-research/src/command_dispatch/ten_minute/path_risk.rs`
- Modify: `tests/ten_minute_path_risk_v2_volatility_head.rs`
- Modify: `crates/trading-research/src/command_cli.rs`

**Step 1: Write failing integration tests**

Train on synthetic rows whose selection segment is deliberately under-covered. Assert the persisted report contains raw/calibrated/constant/V1 metrics by phase, side, quantile and regime; corrections use selection only; holdout produces blockers for coverage, pinball, bootstrap and high-vol tail gates.

**Step 2: Run RED**

Run: `CARGO_INCREMENTAL=0 cargo test --test ten_minute_path_risk_v2_volatility_head`

Expected: report lacks coverage and calibration structures.

**Step 3: Extend training output**

Preserve the existing volatility-head fields and add a new coverage calibration artifact and report. Compute raw predictions before fitting corrections, fit boundaries on training, fit corrections on selection, then evaluate holdout exactly once. Mark historical eligibility separately from `actionable`, which remains false.

**Step 4: Persist isolated files**

The pretraining CLI additionally writes `path_risk_v2_coverage_calibration_v1.json` and `coverage_report_v1.json` inside its new output directory. Existing output refusal and staging cleanup remain unchanged.

**Step 5: Run focused tests and commit**

```bash
cargo fmt --check
CARGO_INCREMENTAL=0 cargo test --test ten_minute_path_risk_v2_volatility_head
CARGO_INCREMENTAL=0 cargo test -p trading-research v2_volatility_pretraining_command_parses
git add crates/trading-research/src/ten_minute_path_risk_v2/volatility_head.rs crates/trading-research/src/command_dispatch/ten_minute/path_risk.rs tests/ten_minute_path_risk_v2_volatility_head.rs crates/trading-research/src/command_cli.rs
git commit -m "feat: gate Path Risk V2 on calibrated coverage"
```

### Task 5: Retrain the isolated historical candidate

**Files:**
- Create output only: `artifacts/research_runs/ten_minute_path_risk_v2_coverage_pretrain_20260824_v1/`

**Step 1: Build release research CLI**

Run: `CARGO_INCREMENTAL=0 cargo build --release --bin trading_research --features research-cli`

Expected: build succeeds.

**Step 2: Train into a new directory**

Run the existing `ten-minute-path-risk pretrain-v2-volatility` command against the verified 12,727-window dataset and V1 artifact, changing only `--output-dir` to the new coverage directory.

Expected: raw and calibrated M2/M3 metrics print; no current model path is replaced.

**Step 3: Audit the result**

Verify source SHA256, split counts, coverage gates, regime counts, artifact `actionable=false`, file hashes, and repeat-run overwrite refusal. Record whether the candidate is historically eligible for Future OOS without changing thresholds.

### Task 6: Future OOS lifecycle

**Files:**
- Create: `crates/trading-research/src/ten_minute_path_risk_v2/future_oos.rs`
- Create: `crates/trading-research/src/ten_minute_path_risk_v2/future_oos/lifecycle.rs`
- Create: `crates/trading-research/src/ten_minute_path_risk_v2/future_oos/persistence.rs`
- Create: `crates/trading-research/src/ten_minute_path_risk_v2/future_oos/report.rs`
- Modify: `crates/trading-research/src/ten_minute_path_risk_v2/mod.rs`
- Modify: `crates/trading-research/src/command_cli/subcommands.rs`
- Modify: `crates/trading-research/src/command_dispatch/ten_minute/path_risk.rs`
- Create: `tests/ten_minute_path_risk_v2_future_oos.rs`

**Step 1: Write lifecycle tests**

Test init, prediction, pending settlement, late settlement, restart recovery, idempotent update, duplicate rejection, state/artifact identity mismatch, regime persistence and raw/calibrated metric reporting. Assert no method mutates calibration parameters.

**Step 2: Run RED**

Run: `CARGO_INCREMENTAL=0 cargo test --test ten_minute_path_risk_v2_future_oos`

Expected: missing OOS API and CLI variants.

**Step 3: Implement lifecycle and persistence**

Reuse existing atomic file and shared OOS lifecycle primitives. Store append-only prediction/settlement rows plus atomic state/report. Refuse artifacts that did not pass historical gates. Always print `RESEARCH ONLY · NO TRADE`.

**Step 4: Add CLI commands**

Add isolated `oos-v2-coverage init|update|status` commands under `ten-minute-path-risk`. Preserve arguments, exit codes and compact output conventions.

**Step 5: Run tests and commit**

```bash
cargo fmt --check
CARGO_INCREMENTAL=0 cargo test --test ten_minute_path_risk_v2_future_oos
CARGO_INCREMENTAL=0 cargo test --test ten_minute_path_risk_cli
git add crates/trading-research/src/ten_minute_path_risk_v2 crates/trading-research/src/command_cli/subcommands.rs crates/trading-research/src/command_dispatch/ten_minute/path_risk.rs tests/ten_minute_path_risk_v2_future_oos.rs
git commit -m "feat: record Path Risk V2 coverage future OOS"
```

### Task 7: Full regression and handoff

**Files:**
- Modify only if required by verified failures.

**Step 1: Run the focused V2 suite**

```bash
CARGO_INCREMENTAL=0 cargo test --test ten_minute_path_risk_v2_volatility --test ten_minute_path_risk_v2_dataset --test ten_minute_path_risk_v2_scale --test ten_minute_path_risk_v2_volatility_head --test ten_minute_path_risk_v2_coverage --test ten_minute_path_risk_v2_regime --test ten_minute_path_risk_v2_calibration --test ten_minute_path_risk_v2_future_oos
python3 -m unittest scripts.tests.test_binance_vision_replay
```

Expected: all pass.

**Step 2: Run workspace checks**

```bash
cargo fmt --check
CARGO_INCREMENTAL=0 cargo check --workspace --all-targets
CARGO_INCREMENTAL=0 cargo test --workspace --all-targets
git diff --check
```

Expected: all pass; any unrelated pre-existing failure is recorded with exact evidence and is not hidden.

**Step 3: Verify compatibility and safety**

Confirm existing V1/V2 artifacts still load, no current model file changed, no historical data was deleted, output directories refuse overwrite, and the new candidate remains non-actionable.
