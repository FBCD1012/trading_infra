# Ten-Minute PathRisk v1 Implementation Plan

> **For Claude:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task.

**Goal:** Build, freeze, and start a standalone direction-neutral model that predicts the post-observation BTC path distribution at 120 and 180 seconds inside each fixed ten-minute window.

**Architecture:** Add an isolated `research::ten_minute_path_risk` package. Its dataset builder reconstructs causal entry snapshots and future path labels from raw pricing anchors and microstructure rows; phase-specific regularized distribution heads are trained with window-grouped chronological validation and persisted as immutable JSON. A separate restart-safe OOS state engine and launcher emit only path start, path update, and path settlement events under `RESEARCH ONLY / NO TRADE`.

**Tech Stack:** Rust, Clap, Serde JSON, append-only CSV, SHA-256 identities, atomic JSON storage, filesystem locks, Bash, Cargo integration tests.

---

### Task 1: Define and reconstruct the direction-neutral path dataset

**Files:**
- Create: `src/research/ten_minute_path_risk/mod.rs`
- Create: `src/research/ten_minute_path_risk/dataset.rs`
- Modify: `src/research/mod.rs`
- Create: `tests/ten_minute_path_risk_dataset.rs`

**Step 1: Write the failing dataset contract tests**

Create fixtures containing one fixed ten-minute anchor plus causal
microstructure rows around 120 seconds, 180 seconds, and settlement. Specify the
wished-for API:

```rust
let dataset = build_path_risk_dataset(
    &markouts,
    &microstructure,
    &PathRiskDatasetConfig::default(),
)?;
assert_eq!(dataset.manifest.independent_windows, 1);
assert_eq!(dataset.rows.len(), 2);
assert_eq!(dataset.rows[0].phase, PathRiskPhase::Seconds120);
assert_eq!(dataset.rows[0].max_up_bps, 8.0);
assert_eq!(dataset.rows[0].max_down_bps, 5.0);
assert_eq!(dataset.rows[0].first_up_offset_ms, Some(30_000));
assert_eq!(dataset.rows[0].first_down_offset_ms, Some(60_000));
assert!(!dataset.manifest.actionable);
```

Add separate tests proving that future features are not copied into the entry
snapshot, rows from the same window share one group ID, and stale/non-high-
quality entry snapshots are rejected with specific counters.

**Step 2: Run tests to verify RED**

Run: `cargo test --test ten_minute_path_risk_dataset -- --nocapture`

Expected: compilation fails because the package and API do not exist.

**Step 3: Implement the minimal dataset types and causal reconstruction**

Define:

```rust
pub enum PathRiskPhase { Seconds120, Seconds180 }

pub struct PathRiskDatasetRow {
    pub window_id: String,
    pub phase: PathRiskPhase,
    pub window_start_ms: i64,
    pub observation_time_ms: i64,
    pub target_settlement_ms: i64,
    pub observation_price: f64,
    pub feature_values: Vec<Option<f64>>,
    pub max_up_bps: f64,
    pub max_down_bps: f64,
    pub max_up_offset_ms: i64,
    pub max_down_offset_ms: i64,
    pub first_up_offset_ms: Option<i64>,
    pub first_down_offset_ms: Option<i64>,
}
```

Select the latest snapshot at or before each scheduled observation, require age
at most 2,000 milliseconds plus high confidence and execution grade, and scan
only later AggTradeLast rows through the fixed settlement boundary. Persist
source hashes, cutoff, row counts, rejection counts, and `actionable=false` in
the manifest.

**Step 4: Run tests to verify GREEN**

Run: `cargo test --test ten_minute_path_risk_dataset -- --nocapture`

Expected: causal reconstruction and rejection tests pass.

**Step 5: Commit**

```bash
git add src/research/ten_minute_path_risk src/research/mod.rs tests/ten_minute_path_risk_dataset.rs
git commit -m "feat: build ten-minute path risk dataset"
```

### Task 2: Add data-driven material scales and distribution inference

**Files:**
- Create: `src/research/ten_minute_path_risk/model.rs`
- Modify: `src/research/ten_minute_path_risk/mod.rs`
- Create: `tests/ten_minute_path_risk_model.rs`

**Step 1: Write failing model behavior tests**

Specify a phase-specific frozen model that accepts only raw causal features and
returns no settlement direction:

```rust
let prediction = predict_path_distribution(&model, &features)?;
assert!(prediction.up_excursion.p50 <= prediction.up_excursion.p80);
assert!(prediction.up_excursion.p80 <= prediction.up_excursion.p95);
assert!(prediction.down_excursion.p50 <= prediction.down_excursion.p80);
assert!(prediction.touch_up.probability_at(4.0)?
    >= prediction.touch_up.probability_at(10.0)?);
assert!((prediction.first_up_probability
    + prediction.first_down_probability
    + prediction.neither_probability - 1.0).abs() < 1e-12);
```

Also assert model validation rejects non-finite coefficients, crossing touch
barriers, a wrong feature count, `actionable=true`, and any serialized field
named `up_probability`, `down_probability`, `m2`, `m3`, or `joint_path`.

**Step 2: Run tests to verify RED**

Run: `cargo test --test ten_minute_path_risk_model -- --nocapture`

Expected: compilation fails because model types and inference are absent.

**Step 3: Implement minimal distribution model contracts**

Add regularized linear quantile heads for upper/lower excursion and timing,
monotone piecewise-linear touch curves, and a three-class softmax first-side
head. Sort quantile outputs to prevent crossing, clamp bps outputs to
non-negative finite values, and normalize softmax probabilities with a stable
log-sum-exp calculation.

The model artifact contains two `PathRiskPhaseModel` values with separate
feature normalization and material-move scales. It never imports or references
`ten_minute_m2` or `crowd_entry_joint_path`.

**Step 4: Run tests to verify GREEN**

Run: `cargo test --test ten_minute_path_risk_model -- --nocapture`

Expected: distribution, monotonicity, normalization, and isolation tests pass.

**Step 5: Commit**

```bash
git add src/research/ten_minute_path_risk/model.rs src/research/ten_minute_path_risk/mod.rs tests/ten_minute_path_risk_model.rs
git commit -m "feat: define path distribution inference"
```

### Task 3: Train with grouped chronological validation and persist artifacts

**Files:**
- Create: `src/research/ten_minute_path_risk/training.rs`
- Create: `src/research/ten_minute_path_risk/metrics.rs`
- Create: `src/research/ten_minute_path_risk/artifact.rs`
- Modify: `src/research/ten_minute_path_risk/mod.rs`
- Create: `tests/ten_minute_path_risk_training.rs`
- Create: `tests/ten_minute_path_risk_artifact.rs`

**Step 1: Write failing split and metric tests**

Build interleaved 120/180-second fixtures for at least twelve windows. Assert:

```rust
let split = chronological_window_split(&rows, 6, 2, 1)?;
assert!(split.training_windows.is_disjoint(&split.selection_windows));
assert!(split.training_windows.is_disjoint(&split.holdout_windows));
assert!(all_rows_for_one_window_stay_in_one_partition(&rows, &split));
assert!(split.training_through_ms < split.selection_from_ms);
assert!(split.selection_through_ms < split.holdout_from_ms);
```

Add hand-calculated pinball-loss, empirical-coverage, first-side Brier/log-loss,
phase-baseline, and blocker tests. Assert learned material scales are fitted
from training rows only.

**Step 2: Run tests to verify RED**

Run: `cargo test --test ten_minute_path_risk_training -- --nocapture`

Run: `cargo test --test ten_minute_path_risk_artifact -- --nocapture`

Expected: compilation fails because training, metrics, and artifact APIs are
missing.

**Step 3: Implement minimal fitting and artifact persistence**

Fit phase-specific P50/P80/P95 regularized quantile regressions using pinball
loss, a first-side softmax head, and touch curves derived from conditional
quantiles plus fitted residual distributions. Select regularization on the
chronological selection set, evaluate final holdout once, and run expanding
walk-forward folds grouped by `window_id`.

Persist the artifact atomically with source hashes, cutoff, features,
normalization, learned scales, phase models, metrics, blockers, state, stable
artifact ID, and `actionable=false`. Reject output reuse with a different
identity.

**Step 4: Run tests to verify GREEN**

Run: `cargo test --test ten_minute_path_risk_training -- --nocapture`

Run: `cargo test --test ten_minute_path_risk_artifact -- --nocapture`

Expected: split, leakage, deterministic fit, metrics, blocker, round-trip, and
identity tests pass.

**Step 5: Commit**

```bash
git add src/research/ten_minute_path_risk tests/ten_minute_path_risk_training.rs tests/ten_minute_path_risk_artifact.rs
git commit -m "feat: train and freeze PathRisk v1"
```

### Task 4: Add a standalone train and read-only status CLI

**Files:**
- Modify: `src/main/cli.rs`
- Modify: `src/main/dispatch.rs`
- Modify: `src/main/tests.rs`
- Create: `tests/ten_minute_path_risk_cli.rs`

**Step 1: Write failing CLI tests**

Specify:

```text
ten-minute-path-risk train --markouts ... --microstructure ... --output ...
ten-minute-path-risk status --output ...
```

Assert `train` accepts explicit input/output paths and causal tolerances,
persists dataset/model/report artifacts, and never accepts an M2/M3/joint-path
artifact argument. Assert `status` is read-only and prints separate 120/180
sample counts, validation metrics, blockers, cutoff, artifact ID, and
`RESEARCH ONLY / NO TRADE`.

**Step 2: Run tests to verify RED**

Run: `cargo test ten_minute_path_risk_cli -- --nocapture`

Expected: parser and process tests fail because the command group is missing.

**Step 3: Implement CLI parsing and dispatch**

Wire the standalone command group to dataset construction, training, atomic
artifact/report persistence, and read-only status. Keep it outside existing
M2/M3 command groups and dashboards.

**Step 4: Run tests to verify GREEN**

Run: `cargo test ten_minute_path_risk_cli -- --nocapture`

Expected: train/status parser, isolation, artifact, and wording tests pass.

**Step 5: Commit**

```bash
git add src/main/cli.rs src/main/dispatch.rs src/main/tests.rs tests/ten_minute_path_risk_cli.rs
git commit -m "feat: add standalone PathRisk CLI"
```

### Task 5: Implement restart-safe future OOS path prediction and settlement

**Files:**
- Create: `src/research/ten_minute_path_risk/future_oos.rs`
- Modify: `src/research/ten_minute_path_risk/mod.rs`
- Modify: `src/main/cli.rs`
- Modify: `src/main/dispatch.rs`
- Create: `tests/ten_minute_path_risk_future_oos.rs`

**Step 1: Write failing runtime lifecycle tests**

Define `init`, `update`, and runtime `status` behavior. Assert a window begins in
waiting state, predicts exactly once at 120 seconds, predicts exactly once at
180 seconds, settles once after a reliable boundary, and survives a state-store
restart without duplicate CSV rows.

Assert strict post-cutoff admission, model/source identity matching, stale
snapshot `NOT EVALUABLE`, path-gap rejection, late-settlement rejection,
exclusive lock behavior, and fail-closed missing artifact behavior.

**Step 2: Run tests to verify RED**

Run: `cargo test --test ten_minute_path_risk_future_oos -- --nocapture`

Expected: runtime API and subcommands are missing.

**Step 3: Implement minimal OOS state engine**

Persist:

```text
path_risk_identity_v1.json
path_risk_runtime_state_v1.json
path_risk_predictions_v1.csv
path_risk_settlements_v1.csv
path_risk_oos_report_v1.json
path_risk_runtime_v1.lock
```

Load only the frozen PathRisk artifact. At each scheduled phase, read the newest
causal eligible snapshot and append a direction-neutral distribution forecast.
After settlement, reconstruct the actual path, append labels plus quantile
coverage/pinball scores, atomically checkpoint state/report, and retain recent
windows. Never retrain inside `update`.

**Step 4: Run tests to verify GREEN**

Run: `cargo test --test ten_minute_path_risk_future_oos -- --nocapture`

Expected: lifecycle, persistence, idempotency, identity, lock, and rejection
tests pass.

**Step 5: Commit**

```bash
git add src/research/ten_minute_path_risk src/main/cli.rs src/main/dispatch.rs tests/ten_minute_path_risk_future_oos.rs
git commit -m "feat: collect PathRisk future OOS"
```

### Task 6: Add the independent concise terminal and launcher

**Files:**
- Create: `scripts/lib/ten_minute_path_risk_dashboard.py`
- Create: `scripts/start_ten_minute_path_risk.sh`
- Create: `tests/test_ten_minute_path_risk_dashboard.py`
- Create: `scripts/tests/test_ten_minute_path_risk_launcher.sh`

**Step 1: Write failing display and launcher tests**

Assert terminal rendering emits only one `[路径开始·120秒]`, one
`[路径更新·180秒]`, one `[路径结算]`, or a specific `NOT EVALUABLE` event per
lifecycle transition. Assert output never includes `UP`, `DOWN`, `多数`, trade
advice, M2/M3 probabilities, or old joint-path text.

Assert the launcher uses a prebuilt release binary, separate output directory,
single-instance guard, one update/status cycle per interval, `--once`, signal
forwarding, and no reference to `start_all_strategy_research.sh`.

**Step 2: Run tests to verify RED**

Run: `python3 -m unittest tests/test_ten_minute_path_risk_dashboard.py`

Run: `bash scripts/tests/test_ten_minute_path_risk_launcher.sh`

Expected: files are missing.

**Step 3: Implement the minimal standalone operator surface**

Render distribution quantiles, first-material-side probabilities, central
interval, actual excursions, first side, and coverage results from the runtime
state/report. The launcher prints `RESEARCH ONLY / NO TRADE`, validates its
arguments, and starts only PathRisk.

**Step 4: Run tests and syntax verification**

Run: `python3 -m unittest tests/test_ten_minute_path_risk_dashboard.py`

Run: `bash scripts/tests/test_ten_minute_path_risk_launcher.sh`

Run: `bash -n scripts/start_ten_minute_path_risk.sh`

Expected: display, isolation, lifecycle, and syntax tests pass.

**Step 5: Commit**

```bash
git add scripts/lib/ten_minute_path_risk_dashboard.py scripts/start_ten_minute_path_risk.sh tests/test_ten_minute_path_risk_dashboard.py scripts/tests/test_ten_minute_path_risk_launcher.sh
git commit -m "feat: add standalone PathRisk terminal"
```

### Task 7: Train the real artifact, initialize OOS, and verify the release

**Files:**
- Create at runtime: `artifacts/research_runs/ten_minute_path_risk_v1_20260814/*`
- Create at runtime: `logs/ten_minute_path_risk_v1/*`
- Modify after evidence: `docs/plans/2026-08-14-ten-minute-path-risk-v1-design.md`

**Step 1: Run focused verification**

Run:

```bash
cargo test --test ten_minute_path_risk_dataset -- --nocapture
cargo test --test ten_minute_path_risk_model -- --nocapture
cargo test --test ten_minute_path_risk_training -- --nocapture
cargo test --test ten_minute_path_risk_artifact -- --nocapture
cargo test --test ten_minute_path_risk_cli -- --nocapture
cargo test --test ten_minute_path_risk_future_oos -- --nocapture
python3 -m unittest tests/test_ten_minute_path_risk_dashboard.py
bash scripts/tests/test_ten_minute_path_risk_launcher.sh
```

Expected: all PathRisk-focused tests pass.

**Step 2: Train from current raw inputs**

Run the release `ten-minute-path-risk train` command against
`logs/ten_minute_pricing_markouts_v4.csv` and
`logs/microstructure_state_samples_v4.csv`, writing to a new immutable research
run directory. Record actual source hashes, eligible windows by phase, rejected
reasons, cutoff, phase baselines, holdout/walk-forward losses, coverage, and
blockers.

Expected: either a valid non-actionable frozen artifact is produced, or the
command fails closed with evidence that a predeclared minimum/gate is not met.
Do not weaken gates to force a model artifact.

**Step 3: Initialize and smoke-test future OOS**

Run `ten-minute-path-risk init` with the frozen artifact and active append-only
sources, then run the standalone launcher with `--once`. Confirm initial update
admits only strictly post-cutoff windows and status remains read-only.

**Step 4: Run full verification**

Run: `cargo fmt --check`

Run: `cargo test`

Run: `bash -n scripts/start_ten_minute_path_risk.sh`

Run: `git diff --check`

Expected: every command exits zero. If the real-data research gates fail, the
software may still pass while the model remains rejected; report those states
separately.

**Step 5: Record evidence and commit**

Append real sample counts, metrics, artifact ID, cutoff, and runtime status to
the design document without changing the approved contract.

```bash
git add docs/plans/2026-08-14-ten-minute-path-risk-v1-design.md
git commit -m "docs: record PathRisk v1 validation"
```

Do not commit append-only live logs. Preserve the frozen research artifact as a
versioned generated artifact only if repository policy permits; otherwise
report its absolute path and SHA-256 identity.
