# Ten-Minute Calibration And Dual-Baseline Implementation Plan

> **For Claude:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task.

**Goal:** Add a versioned, research-only GAM fair-probability model, representative calibration gates, drift monitoring, and phase/regime baselines to the ten-minute candidate pipeline without changing legacy Alpha, Paper, or Live behavior.

**Architecture:** Deterministic model features belong in `features`, frozen model inference belongs in `alpha`, training and statistical validation belong in `research`, and runtime model loading/CSV recording belongs in `app`. Candidate state v4 owns chronological calibration, future-only validation, drift, and dual-baseline evidence. All model/candidate artifacts are versioned, locked, atomic, and forbidden from automatic Paper or Live registration.

**Tech Stack:** Rust 2024, serde JSON/YAML, deterministic batch optimization implemented in-project, existing CSV/storage helpers, Cargo unit and integration tests.

---

## Worktree Constraint

The current workspace contains the uncommitted v1 ten-minute pipeline on which this work depends. Do not create a clean worktree from `HEAD`, because it would omit those dependencies. Do not revert or stage unrelated dirty files. Use narrow patches and verify each touched file explicitly.

### Task 1: Versioned Configuration And Protocol Gates

**Files:**
- Modify: `src/config/research.rs`
- Modify: `src/config/tests.rs`
- Modify: `config.yaml`
- Modify: `src/research/ten_minute_candidates/state.rs`

**Step 1: Write failing configuration tests**

Add tests proving these defaults and YAML overrides exist:

```rust
assert_eq!(config.ten_minute_candidate_mining.calibration_min_events, 300);
assert_eq!(config.ten_minute_candidate_mining.calibration_min_span_hours, 72);
assert_eq!(config.ten_minute_candidate_mining.calibration_min_events_per_session, 50);
assert_eq!(config.ten_minute_candidate_mining.drift_window_count, 3);
assert_eq!(config.ten_minute_candidate_mining.drift_watch_psi, 0.10);
assert_eq!(config.ten_minute_candidate_mining.drift_block_psi, 0.25);
assert!(!config.ten_minute_candidate_mining.auto_register_paper);
assert!(!config.ten_minute_candidate_mining.auto_register_live);
```

Also require versioned v4 paths and a separate frozen fair-model path.

**Step 2: Run the tests and verify RED**

Run:

```bash
cargo test config::tests:: --lib
```

Expected: compile or assertion failure because the new fields do not exist.

**Step 3: Add the minimal configuration**

Add serde-defaulted fields:

```rust
pub calibration_min_span_hours: u64,
pub calibration_min_events_per_session: usize,
pub fair_model_path: String,
pub model_validation_min_events: usize,
pub model_validation_max_ece: f64,
pub drift_window_count: usize,
pub drift_watch_psi: f64,
pub drift_block_psi: f64,
```

Set the feature/state/report versions to v4-compatible names and include every field in `candidate_protocol_hash`. Keep both automatic registration flags false.

**Step 4: Run the tests and verify GREEN**

Run:

```bash
cargo test config::tests:: --lib
```

Expected: PASS.

### Task 2: Representative Calibration And Frozen Distribution Profile

**Files:**
- Create: `src/research/ten_minute_candidates/calibration.rs`
- Modify: `src/research/ten_minute_candidates/mod.rs`
- Modify: `src/research/ten_minute_candidates/features.rs`
- Modify: `src/research/ten_minute_candidates/state.rs`

**Step 1: Write failing calibration tests**

Cover these independent failures:

```rust
assert_eq!(readiness.status, CalibrationStatus::Provisional);
assert!(readiness.blockers.contains(&"events<300".to_string()));
assert!(readiness.blockers.contains(&"span<72h".to_string()));
assert!(readiness.blockers.contains(&"session:US<50".to_string()));
```

Then construct 300 independent events over at least 72 hours with at least 50 events per UTC session and assert readiness becomes `ReadyToFreeze`.

Add a test proving four snapshots from one event count as one independent calibration event.

**Step 2: Run and verify RED**

Run:

```bash
cargo test ten_minute_candidates::calibration --lib
```

Expected: failure because readiness and session profiling are not implemented.

**Step 3: Implement calibration ownership**

Add:

```rust
pub enum MarketSession { Asia, Europe, Us }
pub enum CalibrationStatus { Provisional, ReadyToFreeze, Frozen }
pub struct CalibrationReadiness {
    pub status: CalibrationStatus,
    pub distinct_events: usize,
    pub span_hours: f64,
    pub session_events: BTreeMap<MarketSession, usize>,
    pub blockers: Vec<String>,
}
```

Use UTC `[0,8)`, `[8,16)`, `[16,24)` buckets. Count each event once using its target settlement timestamp. Extend `FrozenFeatureBins` with a calibration distribution profile containing numeric bucket counts, categorical counts, missing counts, first/last event timestamps, and per-session event counts.

Do not call `calibrate_observation_bins` until all readiness gates pass. Persist readiness in state/report output.

**Step 4: Run and verify GREEN**

Run:

```bash
cargo test ten_minute_candidates::calibration --lib
cargo test ten_minute_candidates::features --lib
```

Expected: PASS.

### Task 3: Deterministic Model Features And Regularized GAM

**Files:**
- Create: `src/features/ten_minute_model.rs`
- Modify: `src/features/mod.rs`
- Create: `src/alpha/ten_minute_fair_value.rs`
- Modify: `src/alpha/mod.rs`
- Create: `src/research/ten_minute_fair_value.rs`
- Modify: `src/research/mod.rs`

**Step 1: Write failing feature and model tests**

Test that:

- Feature extraction uses only the fixed allowlist.
- Missing values produce median-imputed values plus explicit missing indicators.
- Four rows from one event have weights summing to one.
- Event-grouped folds never split an event and each validation timestamp is later than all fold-training timestamps.
- A synthetic U-shaped outcome produces a nonlinear GAM response that a straight line cannot express.
- Repeated training returns byte-equivalent model parameters.
- Platt fitting consumes only out-of-fold scores.

Example behavioral assertion:

```rust
assert!(model.predict(&low).up_probability > model.predict(&middle).up_probability);
assert!(model.predict(&high).up_probability > model.predict(&middle).up_probability);
assert_eq!(model_a.protocol_hash, model_b.protocol_hash);
assert_eq!(model_a.coefficients, model_b.coefficients);
```

**Step 2: Run and verify RED**

Run:

```bash
cargo test ten_minute_model --lib
cargo test ten_minute_fair_value --lib
```

Expected: failure because the model types and trainer do not exist.

**Step 3: Implement the frozen model contract**

In `features`, define a versioned typed model input independent from app/research state. In `alpha`, define the serializable frozen artifact and pure inference:

```rust
pub struct FrozenTenMinuteFairModel {
    pub schema_version: String,
    pub model_version: String,
    pub protocol_hash: String,
    pub trained_through_ms: i64,
    pub feature_specs: Vec<FrozenGamFeature>,
    pub coefficients: Vec<f64>,
    pub platt_intercept: f64,
    pub platt_slope: f64,
    pub shadow_actionable: bool,
}
```

Numeric features use standardized linear and hinge bases at frozen quantile knots. Categorical values use frozen one-hot levels. Train weighted logistic loss with L2 regularization and deterministic batch gradient updates with bounded logits, finite-value checks, convergence tolerance, and a maximum iteration count.

Build expanding chronological folds by event cluster. Fit the Platt intercept/slope from out-of-fold logits only, then fit final GAM coefficients using the full accepted calibration cohort. Return an error on non-finite or non-convergent fitting; never persist a partial artifact.

**Step 4: Run and verify GREEN**

Run:

```bash
cargo test ten_minute_model --lib
cargo test ten_minute_fair_value --lib
```

Expected: PASS.

### Task 4: Raw And Fair Probability Runtime Semantics

**Files:**
- Modify: `src/alpha/ten_minute_pricing.rs`
- Modify: `src/app/ten_minute_pricing.rs`
- Modify: `src/research/ten_minute_pricing.rs`
- Modify: `src/config/research.rs`
- Modify: `config.yaml`

**Step 1: Write failing runtime tests**

Prove:

- No model yields raw probability but no fair probability and `calibrated=false`.
- A model with `trained_through_ms >= sample_time_ms` is rejected as future leakage.
- A valid prior model yields separate raw/fair values and uses fair probability for fair expectancy.
- `shadow_actionable` remains false until future-only validation passes.
- v2 CSV records both raw and fair probabilities without mixing the old header.
- The loader rejects incomplete v2 rows and continues to read supported v1 research rows as raw-only legacy inputs where explicitly configured.

**Step 2: Run and verify RED**

Run:

```bash
cargo test app::ten_minute_pricing --lib
cargo test research::ten_minute_pricing --lib
```

Expected: failure because only one uncalibrated probability field exists.

**Step 3: Implement strict as-of inference**

Change estimate semantics to expose:

```rust
pub raw_structural_up_probability: Option<f64>,
pub fair_up_probability: Option<f64>,
pub fair_down_probability: Option<f64>,
pub fair_up_expectancy_r: Option<f64>,
pub fair_down_expectancy_r: Option<f64>,
```

At each configured sample minute, load the frozen model atomically and use it only when `trained_through_ms < generated_at_ms` and the protocol/model schema matches. Missing, stale, future, or invalid models leave fair fields empty and append an explicit blocker.

Write new sample/markout v2 files and pending v2 state paths, leaving v1 files untouched. Keep `allow_paper=false` and `allow_live=false`.

**Step 4: Run and verify GREEN**

Run:

```bash
cargo test app::ten_minute_pricing --lib
cargo test research::ten_minute_pricing --lib
```

Expected: PASS.

### Task 5: Future-Only Model Validation And Drift Monitoring

**Files:**
- Create: `src/research/ten_minute_candidates/drift.rs`
- Modify: `src/research/ten_minute_candidates/mod.rs`
- Modify: `src/research/ten_minute_candidates/state.rs`
- Modify: `src/research/ten_minute_fair_value.rs`

**Step 1: Write failing drift and validation tests**

Cover:

- PSI below `0.10` is Stable.
- One window above `0.25` is Watch.
- Three consecutive windows above `0.25` are Drifted.
- Missingness drift is measured explicitly.
- Drift never changes frozen boundaries or coefficients.
- Only observations strictly after `trained_through_ms` update model validation.
- `shadow_actionable` requires at least 200 independent future events, positive Brier skill versus raw structural probability, lower log loss, acceptable ECE, and non-drifted status.

**Step 2: Run and verify RED**

Run:

```bash
cargo test ten_minute_candidates::drift --lib
cargo test future_only_model_validation --lib
```

Expected: failure because drift and validation state do not exist.

**Step 3: Implement smoothed PSI and validation state**

Use epsilon-smoothed proportions:

```rust
psi += (actual - expected) * (actual / expected).ln();
```

Maintain exactly the configured number of completed drift-window summaries. Watch does not discard evidence; Drifted windows are reported but do not contribute candidate nomination/review or model actionability.

Accumulate weighted Brier score, log loss, ECE bins, and raw-structural baselines by independent future event. Updating actionability may update validation metadata in the model artifact but must never change coefficients or preprocessing.

**Step 4: Run and verify GREEN**

Run:

```bash
cargo test ten_minute_candidates::drift --lib
cargo test future_only_model_validation --lib
```

Expected: PASS.

### Task 6: Phase And Regime Baselines

**Files:**
- Modify: `src/research/ten_minute_candidates/mining.rs`
- Modify: `src/research/ten_minute_candidates/state.rs`
- Modify: `src/config/research.rs`
- Modify: `config.yaml`

**Step 1: Write failing baseline tests**

Build synthetic events proving:

- Phase controls match sample minute and feature availability.
- Regime controls additionally match UTC session and frozen remaining-volatility bucket.
- Condition, phase controls, and regime controls are disjoint within each comparison.
- One-to-one controls are not reused for another condition event in the same candidate metric.
- Missing controls produce `None`, not zero Edge.
- A condition that only exploits a volatility regime has positive phase Edge but approximately zero regime Edge.
- Up and Down metrics both use `+0.8R/-1R`.

**Step 2: Run and verify RED**

Run:

```bash
cargo test ten_minute_candidates::mining --lib
```

Expected: failures because only one phase-like baseline exists.

**Step 3: Implement dual metrics**

Replace ambiguous baseline fields with explicit values:

```rust
pub phase_baseline_samples: usize,
pub phase_baseline_ev_r: Option<f64>,
pub edge_vs_phase_r: Option<f64>,
pub regime_baseline_samples: usize,
pub regime_baseline_ev_r: Option<f64>,
pub edge_vs_regime_r: Option<f64>,
pub phase_p_value: Option<f64>,
pub phase_fdr_q_value: Option<f64>,
pub regime_p_value: Option<f64>,
pub regime_fdr_q_value: Option<f64>,
```

Run BY-FDR separately for phase and regime p-values. Store separate block evidence and bootstrap intervals. Nomination requires both Edges positive. Frozen review uses positive future-only regime Edge CI and regime FDR as primary evidence, with phase Edge remaining positive.

**Step 4: Run and verify GREEN**

Run:

```bash
cargo test ten_minute_candidates::mining --lib
cargo test ten_minute_candidates::state --lib
```

Expected: PASS.

### Task 7: State, Artifact, CLI, And Watcher Integration

**Files:**
- Modify: `src/research/ten_minute_candidates/state.rs`
- Modify: `src/main/dispatch.rs`
- Modify: `scripts/watch_microstructure_edge.sh`
- Modify: `tests/start_services_script.rs`

**Step 1: Write failing integration tests**

Prove that:

- State v3 cannot be loaded as v4 and is left untouched.
- Calibration reports show event count, span, and all three session counts.
- A newly frozen model is written atomically to the configured model path.
- Report JSON includes raw/fair metrics, drift, both baselines, and `paper_live_unchanged=true`.
- Candidate/model failures leave the discovery watcher running.
- Watcher report pruning recognizes only the new v4 prefix and does not delete v3 artifacts.

**Step 2: Run and verify RED**

Run:

```bash
cargo test ten_minute_candidate --lib
cargo test --test start_services_script
bash -n scripts/watch_microstructure_edge.sh
```

Expected: test failures for missing v4 fields; shell syntax remains valid.

**Step 3: Implement integration**

Persist state, report, and model under separate locks/atomic renames. Keep gzip and budget cleanup outside locks and outside the market-data hot path. Update concise CLI output to show:

```text
[TMP] calibration=184/300 span=46/72h sessions=A62/E59/U63 model=Provisional drift=-- tested=0
```

Do not add model decisions to legacy Alpha display or registration.

**Step 4: Run and verify GREEN**

Run:

```bash
cargo test ten_minute_candidate --lib
cargo test --test start_services_script
bash -n scripts/watch_microstructure_edge.sh
```

Expected: PASS.

### Task 8: Legacy Isolation Regression Tests

**Files:**
- Modify: `tests/alpha.rs`
- Modify: `src/app/tests/paper.rs`
- Modify: `src/config/tests.rs`

**Step 1: Add regression tests**

Capture enabled legacy strategy lists before and after loading the new config. Assert R2S-HQ, R2S-ST-FAR, S2C-SHORT-OI-DEPTH-CVD, and MSR-REV-LONG retain their configured stages. Assert no TMP candidate/model ID appears in AlphaRegistry, Paper, or Live.

Also assert ten-minute pricing configuration refuses `allow_paper=true`, `allow_live=true`, or automatic candidate registration during candidate update.

**Step 2: Run and verify tests**

Run:

```bash
cargo test --test alpha
cargo test app::tests::paper --lib
cargo test config::tests:: --lib
```

Expected: PASS without changing legacy strategy predicates.

### Task 9: Complete Verification

**Files:**
- Review all files touched above.

**Step 1: Format and inspect the diff**

Run:

```bash
cargo fmt --all
cargo fmt --all -- --check
git diff --check
git status --short
```

Expected: formatting and diff checks pass; unrelated dirty files remain untouched.

**Step 2: Run focused and full tests**

Run:

```bash
cargo test ten_minute --lib
cargo test --test alpha
cargo test --test start_services_script
cargo test
```

Expected: all configured tests pass; intentionally ignored large historical tests remain ignored.

**Step 3: Build release**

Run:

```bash
cargo build --release
```

Expected: successful release build with no new warnings attributable to this change.

**Step 4: Report operational reset requirements**

State clearly that:

- v3 candidate artifacts were preserved.
- v4 starts a fresh 300-event/72-hour calibration cohort.
- old Alpha/Paper/Live behavior did not change.
- fair probability remains unavailable until a valid frozen model exists.
- shadow actionability requires an additional future-only validation cohort.
