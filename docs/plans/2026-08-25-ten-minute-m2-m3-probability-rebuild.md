# Ten-minute M2/M3 Probability Rebuild Implementation Plan

> **For Claude:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task.

**Goal:** Build isolated, phase-specific M2/M3 probability candidates whose volatility-normalized
features and strict time validation improve real probability quality without modifying the active v3
generation.

**Architecture:** Add a versioned probability-rebuild module beside the existing M2 implementation.
It consumes the immutable reconstructed dataset through the existing loader, fits independent M2 and
M3 heads with a continuous volatility interaction, selects any temperature calibration only from
nested chronological OOF predictions, and writes an atomic non-actionable artifact plus comparison
report. The active v2 schema, live shadow lifecycle, startup scripts, and OOS state remain unchanged.

**Tech Stack:** Rust, serde/JSON, existing M2 logistic/metrics helpers, shared OOS probability metrics,
Cargo integration tests, Binance Vision reconstructed dataset.

---

### Task 1: Lock the V4 probability contract

**Files:**
- Create: `crates/trading-research/src/ten_minute_m2/probability_rebuild.rs`
- Modify: `crates/trading-research/src/ten_minute_m2/mod.rs`
- Test: `tests/ten_minute_m2_m3_probability_rebuild.rs`

**Step 1: Write the failing schema and inference tests**

Add tests that construct one M2 and one M3 artifact and assert:

```rust
assert_eq!(artifact.schema_version, "ten-minute-m2-m3-probability-rebuild.v1");
assert!(!artifact.actionable);
assert_eq!(artifact.phase, M2Phase::M2);
assert!(predict_rebuilt_probability(&artifact, &row)?.up_probability > 0.5);
```

Also assert rejection of actionable artifacts, wrong phase rows, non-positive volatility, negative
temperature slope, and a distance derivative that becomes non-positive inside frozen volatility
support.

**Step 2: Run the focused test and verify RED**

Run:

```bash
cargo test --test ten_minute_m2_m3_probability_rebuild contract -- --nocapture
```

Expected: compile failure because the rebuild API does not exist.

**Step 3: Implement the minimal versioned artifact and inference function**

Define:

```rust
pub struct RebuiltProbabilityArtifactV1 {
    pub schema_version: String,
    pub model_version: String,
    pub protocol_hash: String,
    pub phase: M2Phase,
    pub trained_through_ms: i64,
    pub sigma_reference_bps: f64,
    pub volatility_support_bps: [f64; 2],
    pub feature_means: [f64; 2],
    pub feature_scales: [f64; 2],
    pub coefficients: [f64; 3],
    pub temperature_intercept: f64,
    pub temperature_slope: f64,
    pub blockers: Vec<String>,
    pub actionable: bool,
}
```

Features are exactly `z_remaining` and
`z_remaining * ln(m0_remaining_volatility_bps / sigma_reference_bps)`. Apply the temperature layer
to the raw logit only after validating a positive slope. Reuse the shared sigmoid implementation.

**Step 4: Run the focused test and verify GREEN**

Run the command from Step 2. Expected: all contract tests pass.

**Step 5: Commit**

```bash
git add crates/trading-research/src/ten_minute_m2 tests/ten_minute_m2_m3_probability_rebuild.rs
git commit -m "feat(research): define M2 M3 probability rebuild contract"
```

### Task 2: Fit phase-specific monotone heads

**Files:**
- Create: `crates/trading-research/src/ten_minute_m2/probability_rebuild/training.rs`
- Modify: `crates/trading-research/src/ten_minute_m2/probability_rebuild.rs`
- Test: `tests/ten_minute_m2_m3_probability_rebuild.rs`

**Step 1: Write failing deterministic-fit and monotonicity tests**

Generate ordered synthetic rows for both phases and assert that:

- identical seed/input produces byte-identical coefficients;
- M2 and M3 coefficients are fitted separately;
- the selected L2 comes from the declared grid;
- predictions increase with distance throughout the frozen volatility support;
- a non-monotone fit is rejected rather than clipped after training.

**Step 2: Run and verify RED**

```bash
cargo test --test ten_minute_m2_m3_probability_rebuild training -- --nocapture
```

Expected: failure because the trainer is absent.

**Step 3: Implement minimal ridge-logistic training**

Reuse the existing Newton/gradient fit behavior where possible, but expose a two-feature phase fit.
Standardize using training rows only. Compute the 5th/95th volatility percentiles from training rows,
and validate:

```text
d(logit)/d(distance) > 0
```

at both support endpoints. Do not add probability clipping beyond the shared numerical sigmoid.

**Step 4: Run and verify GREEN**

Run the command from Step 2. Expected: all training tests pass.

**Step 5: Commit**

```bash
git add crates/trading-research/src/ten_minute_m2/probability_rebuild* tests/ten_minute_m2_m3_probability_rebuild.rs
git commit -m "feat(research): fit monotone phase probability heads"
```

### Task 3: Add nested chronological selection

**Files:**
- Create: `crates/trading-research/src/ten_minute_m2/probability_rebuild/validation.rs`
- Modify: `crates/trading-research/src/ten_minute_m2/probability_rebuild.rs`
- Test: `tests/ten_minute_m2_m3_probability_rebuild.rs`

**Step 1: Write failing chronology and leakage tests**

Assert that every fold obeys:

```rust
assert!(fold.training_through_ms < fold.validation_from_ms);
assert!(fold.embargo_events >= 6);
assert!(report.holdout_from_ms > report.development_through_ms);
```

Mutate only holdout labels and prove selected L2, selected calibration method, and fitted development
parameters do not change. Assert identity wins exact metric ties.

**Step 2: Run and verify RED**

```bash
cargo test --test ten_minute_m2_m3_probability_rebuild chronology -- --nocapture
```

Expected: failure because nested validation is absent.

**Step 3: Implement nested expanding-window validation**

Use event clusters rather than individual phase rows. Reserve the final 20% as untouched holdout.
Inside the earlier 80%, select L2 from expanding folds with six-event embargo. Build OOF logits and
compare identity with a positive-slope Platt temperature mapping. Select by Brier then Log Loss;
identity wins ties. Never inspect holdout metrics before selection is frozen.

**Step 4: Run and verify GREEN**

Run the command from Step 2. Expected: chronology and no-leakage tests pass.

**Step 5: Commit**

```bash
git add crates/trading-research/src/ten_minute_m2/probability_rebuild tests/ten_minute_m2_m3_probability_rebuild.rs
git commit -m "feat(research): validate rebuilt probabilities chronologically"
```

### Task 4: Compare current heads and enforce independent gates

**Files:**
- Create: `crates/trading-research/src/ten_minute_m2/probability_rebuild/report.rs`
- Create: `crates/trading-research/src/ten_minute_m2/probability_rebuild/persistence.rs`
- Modify: `crates/trading-research/src/ten_minute_m2/probability_rebuild.rs`
- Test: `tests/ten_minute_m2_m3_probability_rebuild.rs`

**Step 1: Write failing comparison tests**

Create fixtures where only M3 improves and assert M3 is accepted while M2 is rejected. Cover every
gate: Brier, Log Loss, 1% material improvement, ECE, regime ECE, AUC tolerance, high-confidence error,
monotonicity, and transfer-audit joint degradation.

Assert persisted JSON is research-only, deterministic, atomically replaceable, and refuses to
overwrite a different immutable identity.

**Step 2: Run and verify RED**

```bash
cargo test --test ten_minute_m2_m3_probability_rebuild gates -- --nocapture
```

Expected: failure because reports and persistence are absent.

**Step 3: Implement comparison, transfer audit, and persistence**

Refit the current M2-Z and M3-distance feature structures on the same chronological development
cohort, then score those fair baselines and rebuilt heads on identical holdout rows. A fully frozen
model trained through the end of the reconstructed dataset must not be scored on an earlier holdout,
because that would leak training labels. Load the real v3 feature ledger only as a post-selection
transfer audit, where the frozen current models are strictly prior. Emit per-phase `accepted`, `blockers`, metric
deltas, reliability bins, session slices, volatility slices, high-confidence counts, and artifact
hashes. Persist through the shared durable atomic JSON helper.

**Step 4: Run and verify GREEN**

Run the command from Step 2. Expected: all gate/persistence tests pass.

**Step 5: Commit**

```bash
git add crates/trading-research/src/ten_minute_m2/probability_rebuild tests/ten_minute_m2_m3_probability_rebuild.rs
git commit -m "feat(research): gate rebuilt M2 M3 probabilities"
```

### Task 5: Expose an isolated training CLI

**Files:**
- Modify: `crates/trading-research/src/command_cli/subcommands.rs`
- Modify: `crates/trading-research/src/command_dispatch/ten_minute/m2.rs`
- Test: `tests/ten_minute_m2_cli.rs`

**Step 1: Write the failing CLI parse/help test**

Specify:

```text
trading_research ten-minute-m2 rebuild-probability \
  --dataset PATH \
  --current-models-dir PATH \
  --transfer-ledger PATH \
  --output-dir PATH
```

The CLI must print separate M2/M3 current and challenger metrics, acceptance, blockers, source hash,
and `RESEARCH ONLY / NO TRADE`.

**Step 2: Run and verify RED**

```bash
cargo test --test ten_minute_m2_cli rebuild_probability -- --nocapture
```

Expected: parser rejection of the new command.

**Step 3: Implement minimal CLI dispatch**

Wire only the isolated trainer and report. Do not alter the live-shadow or Future OOS commands and do
not add automatic rotation.

**Step 4: Run and verify GREEN**

Run the command from Step 2. Expected: CLI tests pass.

**Step 5: Commit**

```bash
git add crates/trading-research/src/command_cli/subcommands.rs crates/trading-research/src/command_dispatch/ten_minute/m2.rs tests/ten_minute_m2_cli.rs
git commit -m "feat(cli): run isolated M2 M3 probability rebuild"
```

### Task 6: Train on the immutable historical dataset

**Files:**
- Create at runtime: `artifacts/research_runs/ten_minute_m2_m3_probability_rebuild_20260825_v1/*`

**Step 1: Build the release research binary**

```bash
cargo build --release --bin trading_research --features research-cli
```

Expected: successful release build.

**Step 2: Run the isolated training command**

```bash
target/release/trading_research ten-minute-m2 rebuild-probability \
  --dataset /Users/dongqing/trading_system/artifacts/research_runs/ten_minute_binance_vision_replay_20260524_20260821_v1/reconstructed_dataset.json \
  --current-models-dir /Users/dongqing/trading_system/logs/ten_minute_m2_future_oos_v3/models \
  --transfer-ledger /Users/dongqing/trading_system/logs/ten_minute_m2_future_oos_v3/m2_future_feature_ledger_v3.csv \
  --output-dir /Users/dongqing/trading_system/artifacts/research_runs/ten_minute_m2_m3_probability_rebuild_20260825_v1
```

Expected: immutable source identity, separate M2/M3 decisions, no actionable artifact, and no writes
to active v3 logs.

**Step 3: Audit the generated report**

Confirm hashes, chronological cutoffs, event counts, fold chronology, overall/sliced metrics,
monotonicity, transfer metrics, blockers, and independent phase decisions. If neither phase passes,
retain the rejected report as evidence and do not rotate.

**Step 4: Commit only code and durable protocol documentation**

Do not commit generated research artifacts unless the repository's existing artifact policy tracks
that exact directory.

### Task 7: Full verification

**Files:**
- Modify only if a regression is found: files changed in Tasks 1-5

**Step 1: Run formatting and static checks**

```bash
cargo fmt --check
cargo check --workspace --all-targets
git diff --check
```

Expected: all pass.

**Step 2: Run focused and full tests**

```bash
cargo test --test ten_minute_m2_m3_probability_rebuild -- --nocapture
cargo test --test ten_minute_m2_cli -- --nocapture
cargo test --workspace --all-targets
```

Expected: all pass. If sandbox-only port or signal failures occur, rerun the exact failing test in the
required local environment and record both results.

**Step 3: Verify isolation**

```bash
git status --short
git diff --stat HEAD~5..HEAD
```

Expected: no changes in active v3 model/log files, no startup-script behavior change, and unrelated
`artifacts/research_streams/` remains untouched.
