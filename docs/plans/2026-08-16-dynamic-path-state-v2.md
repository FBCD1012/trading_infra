# Dynamic Path State v2 Implementation Plan

> **For Claude:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task.

**Goal:** Build, validate, persist, and independently launch a research-only dynamic path model whose 120-second and 180-second upper/lower P50/P80/P95 bands adapt causally to current market state and completed settlements.

**Architecture:** Keep the current frozen Path-Shape candidate as an immutable base-shape comparator. Fit one causal immediate log-scale head per phase and side from dynamic pre-observation features, then apply quantile-specific six-hour and 48-hour exponentially weighted settlement residual calibration. Persist every frozen prediction, settlement, and state transition in a dedicated Dynamic Path v2 runtime with snapshot-plus-journal recovery.

**Tech Stack:** Rust, serde JSON, CSV append journals, clap, existing PathRisk dataset/live loaders, Python compact dashboard, Bash single-instance launcher, chronological expanding-window replay, Cargo and Python tests.

---

## Fixed Predeclared Semantics

- The model predicts path only: upper/lower P50/P80/P95.
- 120 seconds means the remaining eight-minute path to the fixed boundary.
- 180 seconds means the remaining seven-minute path to the fixed boundary.
- The base candidate is immutable and remains visible in every prediction.
- Immediate scale is one multiplier per phase and side, shared by P50/P80/P95.
- Online calibration is separate per phase, side, and quantile.
- Fast and slow residual weights use six-hour and 48-hour half-lives.
- Residual samples are appended only after an evaluable fixed-boundary settlement.
- Predictions freeze at emission and can never be recomputed in place.
- All outputs remain `RESEARCH ONLY`, `NO TRADE`, and `actionable=false`.
- Dynamic Path uses separate artifacts, locks, logs, and a dedicated launcher.

### Task 1: Build causal dynamic feature rows

**Files:**
- Create: `src/research/ten_minute_path_risk/dynamic_features.rs`
- Modify: `src/research/ten_minute_path_risk/mod.rs`
- Test: `tests/ten_minute_dynamic_path_features.rs`

**Step 1: Write the failing causal-feature test**

Create synthetic high-quality `AggTradeLast` snapshots before and after one
observation. Assert the recipe contains deterministic current-state values for:

- absolute 10/30/60/180-second returns;
- 60/180/300-second backward realized RMS return scale;
- 60/180/300-second backward high-low range;
- short/long scale ratios;
- momentum and CVD acceleration/alignment; and
- varying flow/liquidity inputs.

Mutate every post-observation price and assert the feature vector is unchanged.
Assert unavailable history produces `None`, not zero.

**Step 2: Run the test and verify RED**

Run:

```bash
cargo test -q --test ten_minute_dynamic_path_features causal_features
```

Expected: FAIL because `dynamic_features` and its recipe API do not exist.

**Step 3: Implement the minimal feature recipe**

Add:

```rust
pub struct DynamicPathFeatureRecipe {
    pub source_feature_names: Vec<String>,
    pub transformed_feature_names: Vec<String>,
}

pub struct DynamicPathFeatureRow {
    pub base_row: PathRiskDatasetRow,
    pub feature_names: Vec<String>,
    pub feature_values: Vec<Option<f64>>,
}
```

Use `dataset::load_snapshots` and only the prefix ending at the selected causal
snapshot. Build a wrapper dataset without changing the existing PathRisk v1
row/schema. Drop constant columns during training through the recorded recipe;
do not silently replace missing inputs.

**Step 4: Run the focused test and verify GREEN**

Run:

```bash
cargo test -q --test ten_minute_dynamic_path_features
```

Expected: PASS.

**Step 5: Commit**

```bash
git add src/research/ten_minute_path_risk/dynamic_features.rs \
  src/research/ten_minute_path_risk/mod.rs \
  tests/ten_minute_dynamic_path_features.rs
git commit -m "feat: derive causal Dynamic Path features"
```

### Task 2: Fit and infer immediate dynamic scale heads

**Files:**
- Create: `src/research/ten_minute_path_risk/dynamic_model.rs`
- Modify: `src/research/ten_minute_path_risk/mod.rs`
- Test: `tests/ten_minute_dynamic_path_model.rs`

**Step 1: Write the failing immediate-scale tests**

Use synthetic rows where realized excursion scale increases monotonically with
causal volatility features. Assert:

- four independent heads exist: phase by side;
- high-volatility inputs widen bands and quiet inputs contract them;
- one side can widen while the other contracts;
- the same immediate multiplier applies to all three base quantiles;
- missing inputs use recorded means plus missing indicators;
- multiplier safety bounds are reported when active; and
- final quantiles stay finite, non-negative, and monotone.

**Step 2: Run the test and verify RED**

```bash
cargo test -q --test ten_minute_dynamic_path_model immediate_scale
```

Expected: FAIL because the dynamic model API is absent.

**Step 3: Implement the model contract and optimizer**

Add serializable v2 structures for:

- standardized feature recipe and missing indicators;
- one L2-regularized linear log-scale head per phase/side;
- base-candidate identity;
- declared multiplier bounds;
- candidate/training cutoff identity; and
- raw, immediate, and bound-aware prediction fields.

Fit each head by minimizing the mean upper or lower Pinball loss across raw
P50/P80/P95 multiplied by `exp(linear_head(x))`. Use only training rows and the
existing deterministic optimizer conventions. Validate all lengths, finite
values, non-actionable flags, and content-derived identity.

**Step 4: Run the test and verify GREEN**

```bash
cargo test -q --test ten_minute_dynamic_path_model
```

Expected: PASS.

**Step 5: Commit**

```bash
git add src/research/ten_minute_path_risk/dynamic_model.rs \
  src/research/ten_minute_path_risk/mod.rs \
  tests/ten_minute_dynamic_path_model.rs
git commit -m "feat: fit Dynamic Path immediate scale"
```

### Task 3: Implement fast/slow causal settlement calibration

**Files:**
- Create: `src/research/ten_minute_path_risk/dynamic_state.rs`
- Modify: `src/research/ten_minute_path_risk/mod.rs`
- Test: `tests/ten_minute_dynamic_path_state.rs`

**Step 1: Write failing state tests**

Test each behavior independently:

- six-hour and 48-hour half-life weighting;
- effective sample size calculation;
- phase/side/quantile isolation;
- no calibration before the minimum effective sample threshold;
- slow-state fallback before fast-state eligibility;
- fast weight rising only after supported fast/slow disagreement;
- one outlier cannot dominate the next state;
- duplicate `window_id + phase` update is idempotent;
- rejected or non-evaluable settlement does not update state; and
- prediction at time `t` excludes the settlement at time `t`.

**Step 2: Run the test and verify RED**

```bash
cargo test -q --test ten_minute_dynamic_path_state causal_state
```

Expected: FAIL because the state estimator is absent.

**Step 3: Implement the causal state estimator**

Persist residual observations as stable records containing phase, side,
quantile, prediction identity, settlement time, and log-ratio residual. Compute
weighted residual quantiles causally at prediction time. Put half-lives,
minimum effective samples, regime disagreement threshold, blend limits,
outlier clipping, and retention horizon in one validated config serialized into
the candidate and runtime identity.

Blend in log-multiplier space. Return an explanation with fast/slow
multipliers, effective samples, fast weight, fallback level, and bound flags.

**Step 4: Run the test and verify GREEN**

```bash
cargo test -q --test ten_minute_dynamic_path_state
```

Expected: PASS.

**Step 5: Commit**

```bash
git add src/research/ten_minute_path_risk/dynamic_state.rs \
  src/research/ten_minute_path_risk/mod.rs \
  tests/ten_minute_dynamic_path_state.rs
git commit -m "feat: add dual-speed Dynamic Path state"
```

### Task 4: Add leakage-safe replay training and model selection

**Files:**
- Create: `src/research/ten_minute_path_risk/dynamic_training.rs`
- Modify: `src/research/ten_minute_path_risk/mod.rs`
- Test: `tests/ten_minute_dynamic_path_training.rs`

**Step 1: Write failing chronological replay tests**

Build synthetic complete windows and assert:

- both phases of one window share one fold role;
- an embargo separates training and validation;
- immediate heads fit only on fold training data;
- calibration state seeds only from pre-validation settlements;
- validation predictions replay before their own settlements update state;
- fixed Path-Shape and causal rolling featureless predictions use the same rows;
- metrics are separate by phase and side; and
- each approved acceptance blocker fires on its exact boundary.

**Step 2: Run the test and verify RED**

```bash
cargo test -q --test ten_minute_dynamic_path_training chronological_replay
```

Expected: FAIL because dynamic replay training does not exist.

**Step 3: Implement training, replay, and report structures**

Use three expanding chronological outer folds with one full-window embargo.
Within each fold:

1. load the immutable base Path-Shape prediction;
2. fit immediate heads only on training windows;
3. seed fast/slow state only from settled training windows;
4. predict each validation window causally in timestamp order;
5. score the frozen dynamic prediction;
6. then update state from that settlement; and
7. score the same row against frozen and rolling-featureless comparators.

Persist Pinball loss, marginal coverage, mean widths, bound rates, fold counts,
state fallback rates, and improvements. Implement the approved gates exactly:

- aggregate dynamic Pinball beats frozen Path-Shape;
- each phase does not lose to the causal rolling featureless baseline;
- P50/P80/P95 marginal coverage errors are at most 7.5/5/3 points;
- dynamic mean width is smaller than frozen width with valid coverage; and
- at least two of three folds improve jointly.

Failure returns explicit blockers and `research_rejected`; it never changes a
threshold after evaluation.

**Step 4: Run the focused suite and verify GREEN**

```bash
cargo test -q --test ten_minute_dynamic_path_training
```

Expected: PASS.

**Step 5: Commit**

```bash
git add src/research/ten_minute_path_risk/dynamic_training.rs \
  src/research/ten_minute_path_risk/mod.rs \
  tests/ten_minute_dynamic_path_training.rs
git commit -m "feat: validate Dynamic Path with causal replay"
```

### Task 5: Persist immutable Dynamic Path candidates

**Files:**
- Create: `src/research/ten_minute_path_risk/dynamic_artifact.rs`
- Modify: `src/research/ten_minute_path_risk/mod.rs`
- Test: `tests/ten_minute_dynamic_path_artifact.rs`

**Step 1: Write failing artifact tests**

Assert atomic immutable persistence writes:

- `dynamic_path_candidate_v2.json`;
- `dynamic_path_training_report_v2.json`;
- `dynamic_path_dataset_manifest_v2.json`; and
- a content-derived identity manifest.

Assert a second write refuses to overwrite, a tampered candidate fails hash
validation, and a rejected candidate cannot initialize future OOS.

**Step 2: Run the test and verify RED**

```bash
cargo test -q --test ten_minute_dynamic_path_artifact immutable_candidate
```

Expected: FAIL because persistence is absent.

**Step 3: Implement atomic persistence and validated loading**

Reuse the existing write-to-temporary-then-rename convention. Record exact
base candidate, source data, feature recipe, config, cutoff, model, seed state,
fold evidence, blockers, and `actionable=false`.

**Step 4: Run the test and verify GREEN**

```bash
cargo test -q --test ten_minute_dynamic_path_artifact
```

Expected: PASS.

**Step 5: Commit**

```bash
git add src/research/ten_minute_path_risk/dynamic_artifact.rs \
  src/research/ten_minute_path_risk/mod.rs \
  tests/ten_minute_dynamic_path_artifact.rs
git commit -m "feat: persist Dynamic Path candidates"
```

### Task 6: Add the isolated training command

**Files:**
- Modify: `src/main/cli.rs`
- Modify: `src/main/dispatch.rs`
- Modify: `src/main/tests.rs`
- Modify: `tests/ten_minute_path_risk_cli.rs`

**Step 1: Write failing CLI tests**

Add `ten-minute-path-risk dynamic-train` parsing tests with explicit base
candidate, data sources, output directory, fold settings, scale L2, and state
config. Add an integration test proving the command writes only its dedicated
directory and prints path metrics without UP/DOWN or trading advice.

**Step 2: Run the tests and verify RED**

```bash
cargo test -q --bin trading_system parses_dynamic_path_train
cargo test -q --test ten_minute_path_risk_cli dynamic_path_train
```

Expected: FAIL because the subcommand is absent.

**Step 3: Implement the CLI and compact report**

Build the base and dynamic datasets from the declared sources, load the base
candidate immutably, train/replay the candidate, persist the report, and print
phase/side Pinball, coverage, width, comparator, fallback, and blocker results.

**Step 4: Run the tests and verify GREEN**

Run the two commands from Step 2. Expected: PASS.

**Step 5: Commit**

```bash
git add src/main/cli.rs src/main/dispatch.rs src/main/tests.rs \
  tests/ten_minute_path_risk_cli.rs
git commit -m "feat: add Dynamic Path training command"
```

### Task 7: Implement runtime ledgers and crash-safe recovery

**Files:**
- Create: `src/research/ten_minute_path_risk/dynamic_oos.rs`
- Modify: `src/research/ten_minute_path_risk/mod.rs`
- Test: `tests/ten_minute_dynamic_path_oos.rs`

**Step 1: Write failing lifecycle and persistence tests**

Test:

- initialization only accepts a validation-passed candidate;
- prediction rows contain raw, immediate, fast, slow, blend, and final bands;
- a prediction freezes through settlement;
- settlement appends before exactly one state update;
- prediction, settlement, and update ledgers are idempotent;
- state JSON plus later journal entries reconstruct byte-equivalent state;
- artifact mismatch, journal gap, bad hash, or malformed header blocks startup;
- non-evaluable settlement records a reason and skips state update; and
- runtime paths cannot overlap the current Path-Shape directory.

**Step 2: Run the test and verify RED**

```bash
cargo test -q --test ten_minute_dynamic_path_oos persistence
```

Expected: FAIL because the Dynamic Path runtime is absent.

**Step 3: Implement the dedicated v2 runtime**

Create explicit schemas and filenames for identity, state snapshot, prediction
CSV, settlement CSV, update journal CSV, and report JSON. Reuse the established
fixed-window anchor/path settlement semantics but do not reuse filenames or
locks. Use stable keys and atomic state replacement. Validate journal sequence
and before/after state identities during recovery.

**Step 4: Run the test and verify GREEN**

```bash
cargo test -q --test ten_minute_dynamic_path_oos
```

Expected: PASS.

**Step 5: Commit**

```bash
git add src/research/ten_minute_path_risk/dynamic_oos.rs \
  src/research/ten_minute_path_risk/mod.rs \
  tests/ten_minute_dynamic_path_oos.rs
git commit -m "feat: persist Dynamic Path future OOS"
```

### Task 8: Add independent OOS CLI, dashboard, and launcher

**Files:**
- Modify: `src/main/cli.rs`
- Modify: `src/main/dispatch.rs`
- Modify: `src/main/tests.rs`
- Create: `scripts/lib/dynamic_path_dashboard.py`
- Create: `scripts/start_dynamic_path_oos.sh`
- Create: `scripts/tests/test_dynamic_path_dashboard.py`
- Create: `scripts/tests/test_start_dynamic_path_oos.sh`
- Test: `tests/ten_minute_dynamic_path_oos.rs`

**Step 1: Write failing CLI and script tests**

Add `dynamic-oos init/update/status` parser and integration tests. Add dashboard
tests for prediction, countdown, coverage settlement, bound/fallback display,
deduplication, and no UP/DOWN output. Add launcher tests proving dedicated
binary, directory, lock, log, cursor, and no contact with M2/M3 or Path-Shape.

**Step 2: Run the tests and verify RED**

```bash
cargo test -q --bin trading_system parses_dynamic_path_oos
python3 -m unittest scripts.tests.test_dynamic_path_dashboard
bash scripts/tests/test_start_dynamic_path_oos.sh
```

Expected: FAIL because the CLI, renderer, and launcher are absent.

**Step 3: Implement the separate operational surface**

Use defaults under:

```text
artifacts/research_runs/ten_minute_dynamic_path_oos_v2/
target/dynamic-path-release/release/trading_system
```

Print raw versus dynamic P80, fast/slow state, blend weight, fallback, and
coverage settlement. Keep detailed metrics in files rather than flooding the
terminal. Always print `RESEARCH ONLY | DYNAMIC PATH CANDIDATE | NO TRADE`.

**Step 4: Run the focused tests and verify GREEN**

Run the commands from Step 2 plus:

```bash
cargo test -q --test ten_minute_dynamic_path_oos
```

Expected: PASS.

**Step 5: Commit**

```bash
git add src/main/cli.rs src/main/dispatch.rs src/main/tests.rs \
  scripts/lib/dynamic_path_dashboard.py scripts/start_dynamic_path_oos.sh \
  scripts/tests/test_dynamic_path_dashboard.py \
  scripts/tests/test_start_dynamic_path_oos.sh \
  tests/ten_minute_dynamic_path_oos.rs
git commit -m "feat: launch isolated Dynamic Path OOS"
```

### Task 9: Run full verification and real-data historical training

**Files:**
- Runtime output only: `artifacts/research_runs/ten_minute_dynamic_path_training_v2/`
- Modify after evidence: `docs/plans/2026-08-16-dynamic-path-state-v2-design.md`

**Step 1: Run focused verification**

```bash
cargo test -q --test ten_minute_dynamic_path_features
cargo test -q --test ten_minute_dynamic_path_model
cargo test -q --test ten_minute_dynamic_path_state
cargo test -q --test ten_minute_dynamic_path_training
cargo test -q --test ten_minute_dynamic_path_artifact
cargo test -q --test ten_minute_dynamic_path_oos
python3 -m unittest scripts.tests.test_dynamic_path_dashboard
bash scripts/tests/test_start_dynamic_path_oos.sh
```

Expected: PASS with zero failures.

**Step 2: Run repository verification**

```bash
cargo fmt --check
cargo test -q
git diff --check
```

Expected: PASS. If local-port tests are sandbox-blocked, rerun the exact full
suite with the approved local-test permission and report both outputs.

**Step 3: Train once on current real data**

Run the new immutable training command with the active frozen Path-Shape
candidate and current markout/microstructure sources. Do not stop, restart, or
write into any live runtime directory.

Expected: one immutable candidate/report directory containing exact cutoff,
source hashes, fold metrics, comparator metrics, coverage, width, fallback and
bound rates, blockers, and non-actionable state.

**Step 4: Audit the report before OOS**

Verify each approved gate directly from persisted metrics. If any gate fails,
record the evidence in the design document, keep the candidate rejected, and
do not initialize OOS. If every gate passes, initialize the independent OOS
directory without touching current Path-Shape or M2/M3.

**Step 5: Append evidence and commit**

```bash
git add docs/plans/2026-08-16-dynamic-path-state-v2-design.md
git commit -m "docs: record Dynamic Path v2 evidence"
```

### Task 10: Build the dedicated binary and prove process isolation

**Files:**
- No tracked source change expected
- Build output: `target/dynamic-path-release/release/trading_system`

**Step 1: Build the dedicated release target**

```bash
CARGO_TARGET_DIR=target/dynamic-path-release cargo build --release --bin trading_system
```

Expected: PASS without replacing `target/release/trading_system` or
`target/path-shape-release/release/trading_system`.

**Step 2: Run one isolated launcher cycle**

```bash
bash scripts/start_dynamic_path_oos.sh --once
```

Expected: only the Dynamic Path v2 directory changes.

**Step 3: Verify isolation and persistence**

Confirm:

- M2/M3 process identities and shared binary timestamps are unchanged;
- current Path-Shape files and process identity are unchanged;
- Dynamic Path prediction and state identities agree;
- restarting `--once` creates no duplicate prediction/update rows; and
- the dashboard emits only the compact Dynamic Path lifecycle.

**Step 4: Start continuous OOS only after all historical gates pass**

Use the independent launcher in its own terminal. Do not merge this output
with M2/M3 or current Path-Shape logs.

**Step 5: Record the exact command and status**

Report the dedicated launcher command, candidate identity, OOS start window,
and the 300/500-window review thresholds to the user.
