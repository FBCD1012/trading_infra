# Ten-Minute Path Risk V2 Ensemble Implementation Plan

> **For Claude:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task.

**Goal:** Build an isolated, non-actionable three-head Path Risk V2 that combines volatility-normalized path quantiles, OBI/OFI first-touch probabilities, and state-conditional ensemble weights.

**Architecture:** Keep V1 unchanged and add a sibling `ten_minute_path_risk_v2` research module. Historical Binance replay trains only the volatility head; strictly future live order-book observations train the microstructure head; a later regime head combines the two only after both pass independent gates. Every artifact is immutable, versioned, causal, and fixed to `actionable=false`.

**Tech Stack:** Rust 2024, serde/serde_json, existing probability metrics and atomic persistence, Python standard library replay builder, clap CLI, deterministic in-house HAR/SHAR, quantile boosted stumps, multinomial logistic/GAM candidates, and four-state HMM.

---

## Milestone 1: Historical Volatility Head

### Task 1: Freeze V2 contracts and volatility primitives

**Files:**
- Create: `crates/trading-research/src/ten_minute_path_risk_v2/mod.rs`
- Create: `crates/trading-research/src/ten_minute_path_risk_v2/volatility.rs`
- Modify: `crates/trading-research/src/lib.rs`
- Test: `tests/ten_minute_path_risk_v2_volatility.rs`

**Step 1: Write failing hand-calculation tests**

Add tests for log returns `[0.01, -0.02, 0.03]` asserting realized variance, positive/negative semivariance, bipower variation, non-negative jump variation, realized quarticity, and explicit rejection of non-finite or insufficient input.

**Step 2: Run the focused test and verify RED**

Run:

```bash
cargo test --test ten_minute_path_risk_v2_volatility
```

Expected: compilation fails because `ten_minute_path_risk_v2` does not exist.

**Step 3: Implement minimal deterministic primitives**

Expose a value type equivalent to:

```rust
pub struct RealizedVariationV1 {
    pub realized_variance: f64,
    pub positive_semivariance: f64,
    pub negative_semivariance: f64,
    pub bipower_variation: f64,
    pub jump_variation: f64,
    pub jump_ratio: f64,
    pub realized_quarticity: f64,
}
```

Use log returns, validate timestamp/price order before calling the primitive, clamp only round-off-level negative jump variation to zero, and never impute missing values.

**Step 4: Run focused tests and formatting**

Run:

```bash
cargo test --test ten_minute_path_risk_v2_volatility
cargo fmt --check
```

Expected: PASS.

**Step 5: Commit**

```bash
git add crates/trading-research/src/ten_minute_path_risk_v2 crates/trading-research/src/lib.rs tests/ten_minute_path_risk_v2_volatility.rs
git commit -m "feat: add Path Risk V2 volatility primitives"
```

### Task 2: Build the V2 historical volatility dataset

**Files:**
- Modify: `scripts/lib/binance_vision_replay.py`
- Modify: `scripts/build_ten_minute_binance_vision_path_replay.py`
- Modify: `scripts/tests/test_binance_vision_replay.py`

**Step 1: Add failing replay tests**

Create a short ordered aggregate-trade fixture that crosses an M2 observation. Assert that the builder uses only trades at or before observation time for 10/30/60/180-second returns and variation features, uses later trades only for MFE/MAE labels, and emits no OBI/OFI/cancel/refill field.

**Step 2: Run and verify RED**

Run:

```bash
python3 -m unittest scripts.tests.test_binance_vision_replay
```

Expected: FAIL because `ten_minute_path_risk_v2_dataset.v1` is not emitted.

**Step 3: Extend the streaming builder**

Emit a new immutable `path_v2_dataset_v1.json.gz` alongside—not instead of—the V1 dataset. Each phase row contains source identity, fixed event boundaries, pre-observation returns and variation features, trade arrival/buy-sell facts, remaining-volatility source, normalized and raw path labels, and explicit `microstructure_features=null`.

Do not retain the full trade stream in memory. Maintain rolling deques for the maximum 180-second feature horizon and the existing record-extrema label compressor.

**Step 4: Add schema and provenance checks**

The manifest must bind protocol, source hashes, row count, phase count, first/last event, exact decompressed dataset SHA-256, feature names, and `actionable=false`. Reject duplicate windows, missing phases, out-of-order trades, non-finite values, and any historical microstructure field.

**Step 5: Run focused tests**

Run:

```bash
python3 -m unittest scripts.tests.test_binance_vision_replay
```

Expected: PASS.

**Step 6: Commit**

```bash
git add scripts/lib/binance_vision_replay.py scripts/build_ten_minute_binance_vision_path_replay.py scripts/tests/test_binance_vision_replay.py
git commit -m "feat: build Path Risk V2 historical features"
```

### Task 3: Load and validate V2 historical rows in Rust

**Files:**
- Create: `crates/trading-research/src/ten_minute_path_risk_v2/dataset.rs`
- Modify: `crates/trading-research/src/ten_minute_path_risk_v2/mod.rs`
- Test: `tests/ten_minute_path_risk_v2_dataset.rs`

**Step 1: Write failing loader tests**

Test valid JSON and gzip loading, exact protocol, reconstructed quality, `actionable=false`, M2/M3 pairing, chronological order, ten-minute boundaries, label non-negativity, feature finiteness, dataset hash identity, and rejection of any synthetic OBI.

**Step 2: Run and verify RED**

```bash
cargo test --test ten_minute_path_risk_v2_dataset
```

**Step 3: Implement the immutable loader**

Define phase rows separately from V1. Preserve raw bps labels and calculate normalized labels only after the scale model is fit on the training partition. Load `.json` and `.json.gz`; use existing atomic/schema utilities where possible.

**Step 4: Run focused tests**

```bash
cargo test --test ten_minute_path_risk_v2_dataset
```

Expected: PASS.

**Step 5: Commit**

```bash
git add crates/trading-research/src/ten_minute_path_risk_v2 tests/ten_minute_path_risk_v2_dataset.rs
git commit -m "feat: load Path Risk V2 historical datasets"
```

### Task 4: Fit causal HAR/SHAR remaining-volatility scales

**Files:**
- Create: `crates/trading-research/src/ten_minute_path_risk_v2/scale.rs`
- Create: `crates/trading-research/src/ten_minute_path_risk_v2/split.rs`
- Modify: `crates/trading-research/src/ten_minute_path_risk_v2/mod.rs`
- Test: `tests/ten_minute_path_risk_v2_scale.rs`

**Step 1: Write failing causality and fit tests**

Test grouped M2/M3 chronological split, six-window embargo, training-only normalization, positive scale output, deterministic ridge fitting, SHAR asymmetry, and no use of holdout labels.

**Step 2: Run and verify RED**

```bash
cargo test --test ten_minute_path_risk_v2_scale
```

**Step 3: Implement two transparent candidates**

Fit phase-specific ridge HAR and SHAR candidates on log future realized variance using observation-only multi-scale RV, signed semivariance, quarticity, jump ratio, remaining seconds, and session. Select regularization only on chronological selection folds.

**Step 4: Run focused tests**

```bash
cargo test --test ten_minute_path_risk_v2_scale
```

Expected: PASS.

**Step 5: Commit**

```bash
git add crates/trading-research/src/ten_minute_path_risk_v2 tests/ten_minute_path_risk_v2_scale.rs
git commit -m "feat: fit causal remaining volatility scales"
```

### Task 5: Compare linear quantiles and quantile boosted stumps

**Files:**
- Create: `crates/trading-research/src/ten_minute_path_risk_v2/quantile.rs`
- Create: `crates/trading-research/src/ten_minute_path_risk_v2/boosting.rs`
- Create: `crates/trading-research/src/ten_minute_path_risk_v2/volatility_head.rs`
- Modify: `crates/trading-research/src/ten_minute_path_risk_v2/mod.rs`
- Test: `tests/ten_minute_path_risk_v2_volatility_head.rs`

**Step 1: Write failing algorithm tests**

Test pinball gradients, deterministic best split, training-only cut points, shrinkage, maximum tree/stump count, finite inference, monotone non-crossing P50/P80/P95 projection, and a synthetic nonlinear case where boosted stumps beat the linear candidate.

**Step 2: Run and verify RED**

```bash
cargo test --test ten_minute_path_risk_v2_volatility_head
```

**Step 3: Implement minimal candidates**

Reuse the existing linear quantile logic through a narrow adapter. Implement deterministic shallow quantile boosted stumps in Rust rather than introducing a native LightGBM dependency. Freeze depth, learning-rate, minimum leaf weight, L2 leaf penalty, and maximum iterations in the selection grid.

**Step 4: Add event-block model selection**

Select only when a candidate improves joint up/down pinball loss against phase-only, HAR/SHAR-scale-only, and frozen V1 predictions on identical rows. Report empirical P50/P80/P95 coverage and session/volatility stratification.

**Step 5: Run focused tests**

```bash
cargo test --test ten_minute_path_risk_v2_volatility_head
```

Expected: PASS.

**Step 6: Commit**

```bash
git add crates/trading-research/src/ten_minute_path_risk_v2 tests/ten_minute_path_risk_v2_volatility_head.rs
git commit -m "feat: train Path Risk V2 volatility head"
```

### Task 6: Add isolated pretraining CLI and run the real comparison

**Files:**
- Create: `crates/trading-research/src/ten_minute_path_risk_v2/artifact.rs`
- Create: `crates/trading-research/src/ten_minute_path_risk_v2/report.rs`
- Modify: `crates/trading-research/src/command_dispatch/ten_minute/path_risk.rs`
- Modify: `src/main.rs`
- Modify: `src/main/tests.rs`
- Test: `tests/ten_minute_path_risk_v2_cli.rs`

**Step 1: Write failing CLI and persistence tests**

Add `ten-minute-path-risk-v2 pretrain-volatility --dataset --v1-artifact --output-dir`. Assert required explicit paths, immutable output, atomic staging, `actionable=false`, reconstructed blocker, and no update to any current model path.

**Step 2: Run and verify RED**

```bash
cargo test --test ten_minute_path_risk_v2_cli
```

**Step 3: Implement the command and report**

Persist candidate artifacts, identical-row baseline comparisons, fold metrics, coverage, stratification, selected hyperparameters, blockers, and hashes. State is `RESEARCH_REJECTED` unless every volatility-head gate passes; passing state is only `VOLATILITY_HEAD_CANDIDATE`.

**Step 4: Run focused and workspace checks**

```bash
cargo test --test ten_minute_path_risk_v2_cli
cargo fmt --check
cargo check --workspace --all-targets
```

Expected: PASS.

**Step 5: Build release and run real pretraining**

```bash
cargo build --release --bin trading_research --features research-cli
target/release/trading_research ten-minute-path-risk-v2 pretrain-volatility \
  --dataset /Users/dongqing/trading_system/artifacts/research_runs/ten_minute_binance_vision_path_replay_20260524_20260821_v1/path_v2_dataset_v1.json.gz \
  --v1-artifact /Users/dongqing/trading_system/artifacts/research_runs/ten_minute_path_risk_v1/path_risk_v1.json \
  --output-dir /Users/dongqing/trading_system/artifacts/research_runs/ten_minute_path_risk_v2_volatility_pretrain_20260824_v1
```

Expected: output exists once, refuses overwrite, and prints candidate-versus-baseline metrics without a trading direction.

**Step 6: Commit**

```bash
git add crates/trading-research/src/ten_minute_path_risk_v2 crates/trading-research/src/command_dispatch/ten_minute/path_risk.rs src/main.rs src/main/tests.rs tests/ten_minute_path_risk_v2_cli.rs
git commit -m "feat: pretrain Path Risk V2 volatility head"
```

## Milestone 2: Future OOS Microstructure Head

### Task 7: Freeze the live OBI/OFI feature ledger

**Files:**
- Create: `crates/trading-research/src/ten_minute_path_risk_v2/microstructure.rs`
- Create: `crates/trading-research/src/ten_minute_path_risk_v2/future_oos.rs`
- Create: `crates/trading-research/src/ten_minute_path_risk_v2/future_oos/persistence.rs`
- Modify: `crates/trading-research/src/ten_minute_path_risk_v2/mod.rs`
- Modify: `crates/trading-research/src/command_dispatch/ten_minute/path_risk.rs`
- Test: `tests/ten_minute_path_risk_v2_microstructure.rs`

**Step 1: Write failing event-sequence tests**

Test weighted L1/L5/L10 OBI, delta/persistence, MLOFI, microprice, book slope, add/cancel/execute imbalance, cancel-to-execute ratio, depletion, refill, and resiliency from explicit ordered book events. Assert stale snapshots, sequence gaps, crossed books, missing coverage, and future events are rejected rather than imputed.

**Step 2: Run and verify RED**

```bash
cargo test --test ten_minute_path_risk_v2_microstructure
```

**Step 3: Implement the pure feature builder**

Keep feature engineering in research/core facts and lifecycle/persistence in research. Reuse existing L1/L5/L10 and MLOFI facts where identities match; calculate lifecycle features only from raw book events, never from aggregate trades.

**Step 4: Add append-only Future OOS collection**

Add `collect-microstructure` init/update/status commands. Freeze the next eligible window, write M2/M3 observations once, settle paths once, retain explicit missing reasons, recover idempotently after restart, and never backfill a prediction after its observation boundary.

**Step 5: Run focused tests and commit**

```bash
cargo test --test ten_minute_path_risk_v2_microstructure
git add crates/trading-research/src/ten_minute_path_risk_v2 crates/trading-research/src/command_dispatch/ten_minute/path_risk.rs tests/ten_minute_path_risk_v2_microstructure.rs
git commit -m "feat: collect Path Risk V2 microstructure OOS"
```

### Task 8: Train and gate first-touch candidates

**Files:**
- Create: `crates/trading-research/src/ten_minute_path_risk_v2/first_touch.rs`
- Create: `crates/trading-research/src/ten_minute_path_risk_v2/calibration.rs`
- Modify: `crates/trading-research/src/ten_minute_path_risk_v2/report.rs`
- Test: `tests/ten_minute_path_risk_v2_first_touch.rs`

**Step 1: Write failing probability tests**

Test multinomial normalization, weighted log loss/Brier, OBI-only baseline, regularized logistic fit, deterministic GAM bins, shallow classifier selection, classwise reliability, ECE, and high-confidence wrong-call accounting.

**Step 2: Run and verify RED**

```bash
cargo test --test ten_minute_path_risk_v2_first_touch
```

**Step 3: Implement candidates and nested selection**

Train phase-specific UP-first/DOWN-first/NEITHER candidates. Select on event-block walk-forward Log Loss then Brier, requiring improvement over class-frequency and OBI-only baselines. Compare identity, Platt, and isotonic only on a later calibration segment; reject calibration if either Brier or Log Loss worsens.

**Step 4: Run tests and commit**

```bash
cargo test --test ten_minute_path_risk_v2_first_touch
git add crates/trading-research/src/ten_minute_path_risk_v2 tests/ten_minute_path_risk_v2_first_touch.rs
git commit -m "feat: train Path Risk V2 first-touch head"
```

## Milestone 3: State-Conditional Ensemble

### Task 9: Fit and audit the regime head

**Files:**
- Create: `crates/trading-research/src/ten_minute_path_risk_v2/regime.rs`
- Test: `tests/ten_minute_path_risk_v2_regime.rs`

**Step 1: Write failing state tests**

Test deterministic four-state bins, causal HMM forward filtering, training-only emission/transition parameters, row probabilities summing to one, restart state identity, and rejection of degenerate state collapse.

**Step 2: Run and verify RED**

```bash
cargo test --test ten_minute_path_risk_v2_regime
```

**Step 3: Implement bins and HMM candidates**

Inputs are realized/semivariance scale, jump ratio, volatility acceleration, spread/depth, trade arrival intensity, and resiliency. Select HMM only if it improves held-out conditional likelihood and state persistence without collapsing most mass into one state; otherwise persist deterministic bins as the selected state head.

**Step 4: Run tests and commit**

```bash
cargo test --test ten_minute_path_risk_v2_regime
git add crates/trading-research/src/ten_minute_path_risk_v2/regime.rs tests/ten_minute_path_risk_v2_regime.rs
git commit -m "feat: add Path Risk V2 regime head"
```

### Task 10: Assemble and gate the three-head artifact

**Files:**
- Create: `crates/trading-research/src/ten_minute_path_risk_v2/ensemble.rs`
- Modify: `crates/trading-research/src/ten_minute_path_risk_v2/artifact.rs`
- Modify: `crates/trading-research/src/ten_minute_path_risk_v2/report.rs`
- Modify: `crates/trading-research/src/command_dispatch/ten_minute/path_risk.rs`
- Test: `tests/ten_minute_path_risk_v2_ensemble.rs`

**Step 1: Write failing integration tests**

Test state-weighted probability mixture, state-scaled but non-crossing path quantiles, missing-head blockers, immutable component hashes, no V1 fallback, probability normalization, split-conformal coverage reporting, and `actionable=false` under every state.

**Step 2: Run and verify RED**

```bash
cargo test --test ten_minute_path_risk_v2_ensemble
```

**Step 3: Implement assembly and release gates**

Add `assemble-ensemble --volatility-head --microstructure-head --regime-head --output-dir`. Refuse assembly unless identities, cutoffs, phase contracts, feature schemas, and Future OOS boundaries are compatible. Persist all gate results; passing creates `COLLECTING_FUTURE_OOS`, never an execution-grade artifact.

**Step 4: Run complete verification**

```bash
cargo fmt --check
cargo check --workspace --all-targets
cargo test --workspace --all-targets
git diff --check
```

Expected: PASS, with V1 golden tests unchanged.

**Step 5: Commit**

```bash
git add crates/trading-research/src/ten_minute_path_risk_v2 crates/trading-research/src/command_dispatch/ten_minute/path_risk.rs tests/ten_minute_path_risk_v2_ensemble.rs
git commit -m "feat: assemble Path Risk V2 ensemble"
```

### Task 11: Produce the research handoff report

**Files:**
- Create: `docs/research/ten-minute-path-risk-v2-results.md`
- Modify: `docs/operations/ten-minute-m0-probability.md` only if a new research command needs discoverability

**Step 1: Audit identical-row evidence**

Record sample counts, exact cutoffs, source hashes, phase/session/regime coverage, V1 and all naive baselines, candidate metrics, calibration deltas, high-confidence errors, blockers, and whether each head passed.

**Step 2: Verify no runtime behavior changed**

Run the V1 golden tests, inspect supported runtime model paths, and confirm no V2 artifact is referenced by production configuration or launch scripts.

**Step 3: Commit**

```bash
git add docs/research/ten-minute-path-risk-v2-results.md docs/operations/ten-minute-m0-probability.md
git commit -m "docs: report Path Risk V2 evidence"
```

## Stop Conditions

- Stop after Milestone 1 if no volatility candidate beats all identical-row baselines; do not collect OBI merely to rescue a failed scale model.
- Stop before first-touch training if the live ledger lacks causal add/cancel/execute coverage or all rows share one spoof/liquidity state.
- Stop before ensemble assembly if any child head is rejected, if calibration worsens Brier or Log Loss, or if one session/regime supplies the entire improvement.
- Never replace V1, enable trading, delete historical artifacts, or change existing CSV/JSON/SQLite schemas as part of this plan.
