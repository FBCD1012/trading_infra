# Ten-Minute M0 Probability Model Implementation Plan

> **For Claude:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task.

**Goal:** Build two research-only M0 probability models for the main ten-minute pipeline, validate them with leakage-safe chronological OOS evidence, and expose them through a standalone read-only CLI.

**Architecture:** M0 feature construction stays in `features`, frozen statistical artifacts and pure inference stay in `alpha`, dataset/training/calibration/governance stay in `research`, and sampling/snapshot/CLI ownership stays in `app` and `main`. The Internal model is Binance-only; the Poly Challenger uses the same eligible Internal event subset plus timely aligned Polymarket inputs. Dedicated v1 artifacts and CSVs prevent mixing this protocol with the existing phase model or Crowd Entry.

**Tech Stack:** Rust 2024, serde JSON/YAML, clap, chrono, deterministic in-project GAM/logistic optimization, append-only CSV helpers, Cargo unit/integration tests.

---

## Worktree And Safety Contract

Implement only in:

```text
/Users/dongqing/trading_system/.worktrees/ten-minute-m0-probability
```

Branch:

```text
codex/ten-minute-m0-probability
```

Do not modify or stage generated files under `logs/` or unrelated untracked
artifacts in the main checkout. The new model remains Research/Shadow. Do not
enable Paper, Live, automatic strategy registration, collector supervision, or
service restart behavior.

### Task 1: Dedicated Configuration And Protocol Identity

**Files:**
- Modify: `src/config/research.rs`
- Modify: `src/config.rs`
- Modify: `src/config/tests.rs`
- Modify: `config.yaml`
- Test: `src/config/tests.rs`

**Step 1: Write failing configuration tests**

Add tests asserting a dedicated `ten_minute_m0_probability` section exists with
these defaults:

```rust
assert!(config.ten_minute_m0_probability.enabled);
assert_eq!(config.ten_minute_m0_probability.sample_minute, 0);
assert_eq!(config.ten_minute_m0_probability.min_future_events, 240);
assert_eq!(config.ten_minute_m0_probability.min_future_span_hours, 48);
assert_eq!(config.ten_minute_m0_probability.min_events_per_session, 50);
assert_eq!(config.ten_minute_m0_probability.min_events_per_volatility_bucket, 50);
assert_eq!(config.ten_minute_m0_probability.max_ece, 0.04);
assert!(!config.ten_minute_m0_probability.allow_paper);
assert!(!config.ten_minute_m0_probability.allow_live);
assert!(!config.ten_minute_m0_probability.auto_register);
```

Assert the four dedicated output paths match the approved design and add a
runtime snapshot path such as `logs/ten_minute_m0_runtime_v1.json`.

**Step 2: Run the test and verify RED**

Run:

```bash
cargo test config::tests::ten_minute_m0 --lib
```

Expected: compile failure because the new configuration type and field do not
exist.

**Step 3: Implement the minimal configuration**

Add a serde-defaulted `TenMinuteM0ProbabilityConfig` with:

```rust
pub struct TenMinuteM0ProbabilityConfig {
    pub enabled: bool,
    pub sample_minute: u32,
    pub internal_model_path: String,
    pub poly_model_path: String,
    pub validation_state_path: String,
    pub predictions_path: String,
    pub runtime_state_path: String,
    pub poly_quote_max_age_ms: i64,
    pub min_future_events: usize,
    pub min_future_span_hours: u64,
    pub min_events_per_session: usize,
    pub min_events_per_volatility_bucket: usize,
    pub min_high_confidence_events: usize,
    pub max_ece: f64,
    pub allow_paper: bool,
    pub allow_live: bool,
    pub auto_register: bool,
}
```

Validate `sample_minute == 0`, positive counts, finite ECE in `(0, 1)`, and all
three execution flags false. Add every behavior-affecting field to a stable M0
protocol hash helper.

**Step 4: Run the test and verify GREEN**

Run:

```bash
cargo test config::tests::ten_minute_m0 --lib
```

Expected: PASS.

**Step 5: Commit**

```bash
git add src/config/research.rs src/config.rs src/config/tests.rs config.yaml
git commit -m "feat: configure standalone M0 probability research"
```

### Task 2: M0-Only Dataset Admission And Leakage Rejection

**Files:**
- Create: `src/research/ten_minute_m0_probability.rs`
- Modify: `src/research/mod.rs`
- Modify: `src/research/ten_minute_pricing.rs`
- Test: `tests/ten_minute_m0_dataset.rs`

**Step 1: Write failing dataset tests**

Create fixture records for M0, M3, duplicates, late markouts, inconsistent
contracts, and contexts containing outcome-derived path values. Assert:

```rust
assert_eq!(dataset.events.len(), 1);
assert_eq!(summary.rejected_non_m0, 1);
assert_eq!(summary.rejected_duplicate_event, 1);
assert_eq!(summary.rejected_late, 1);
assert_eq!(dataset.events[0].sample_minute, 0);
```

Add a test proving the admitted feature source is the frozen `context_json` as
of `sample_time_ms`, while `settlement_price`, `outcome`, MFE, MAE, and
post-M0 strike-crossing summaries are unavailable to feature construction.

**Step 2: Run and verify RED**

```bash
cargo test --test ten_minute_m0_dataset
```

Expected: compile failure because the M0 dataset module does not exist.

**Step 3: Implement minimal admission**

Add:

```rust
pub struct M0Dataset {
    pub events: Vec<M0SettledEvent>,
    pub summary: M0DatasetSummary,
}

pub fn build_m0_dataset(
    loaded: &LoadedTenMinutePricingMarkouts,
    expected_protocol_hash: &str,
    sample_capture_max_delay_ms: i64,
) -> anyhow::Result<M0Dataset>;
```

Initialize audit counters from the complete loader result so late, malformed,
legacy, and protocol-mismatched source rows remain visible after admission.
Sort accepted rows by `(target_markout_ms, event_cluster_id, sample_time_ms)`.
Require v4-compatible typed context, exact protocol, M0 capture within the
configured delay, and one deterministic row per event. Reject rather than
average duplicate events.

**Step 4: Run and verify GREEN**

```bash
cargo test --test ten_minute_m0_dataset
```

Expected: PASS.

**Step 5: Commit**

```bash
git add src/research/ten_minute_m0_probability.rs src/research/mod.rs src/research/ten_minute_pricing.rs tests/ten_minute_m0_dataset.rs
git commit -m "feat: build leakage-safe M0 probability dataset"
```

### Task 3: Typed Internal And Poly Feature Contracts

**Files:**
- Create: `src/features/ten_minute_m0_probability.rs`
- Modify: `src/features/mod.rs`
- Test: `tests/ten_minute_m0_features.rs`

**Step 1: Write failing feature tests**

Assert the Internal allowlist contains only approved Binance/base/order-book
features, the Poly allowlist adds only approved aligned quote fields, and no
future field can be represented:

```rust
assert!(!M0_INTERNAL_FEATURE_NAMES.contains(&"mfe_bps"));
assert!(!M0_INTERNAL_FEATURE_NAMES.contains(&"mae_bps"));
assert!(!M0_INTERNAL_FEATURE_NAMES.contains(&"settlement_price"));
assert!(M0_POLY_FEATURE_NAMES.contains(&"market_up_probability"));
```

Test missing absorption/refill becomes `None`, not zero. Test stale or
misaligned Poly data returns `PolyEligibility::Unavailable` with a precise
blocker.

**Step 2: Run and verify RED**

```bash
cargo test --test ten_minute_m0_features
```

Expected: compile failure because typed M0 features do not exist.

**Step 3: Implement minimal feature extraction**

Define:

```rust
pub struct M0InternalInput { /* typed optional facts */ }
pub struct M0PolyInput {
    pub internal: M0InternalInput,
    pub market_up_probability: f64,
    pub probability_change_10s: Option<f64>,
    pub probability_change_30s: Option<f64>,
    pub spread: Option<f64>,
    pub quote_age_ms: i64,
}
```

Build these only from `TenMinutePricingContextV1`. Require order-book readiness
for Internal. Require exact contract window alignment and quote age within the
configured limit for Poly.

**Step 4: Run and verify GREEN**

```bash
cargo test --test ten_minute_m0_features
```

Expected: PASS.

**Step 5: Commit**

```bash
git add src/features/ten_minute_m0_probability.rs src/features/mod.rs tests/ten_minute_m0_features.rs
git commit -m "feat: define M0 internal and Poly feature contracts"
```

### Task 4: Frozen M0 Model Artifacts And Strict As-Of Inference

**Files:**
- Create: `src/alpha/ten_minute_m0_probability.rs`
- Modify: `src/alpha/mod.rs`
- Test: `tests/ten_minute_m0_inference.rs`

**Step 1: Write failing inference tests**

Test deterministic encoding, explicit missing indicators, schema/protocol
validation, model-kind validation, and strict prior-time loading:

```rust
assert!(predict_m0_probability(&model, &input, model.trained_through_ms).is_err());
assert_eq!(prediction.down_probability, 1.0 - prediction.up_probability);
assert!(prediction.up_probability.is_finite());
```

Add a test proving an Internal artifact cannot decode as Poly and a model with
non-finite coefficients or non-positive Platt slope is rejected.

**Step 2: Run and verify RED**

```bash
cargo test --test ten_minute_m0_inference
```

Expected: compile failure because the M0 artifact contract does not exist.

**Step 3: Implement minimal artifact and inference**

Add a versioned artifact similar to the existing frozen ten-minute GAM, but with
an explicit kind and M0-only protocol:

```rust
pub enum M0ModelKind { Internal, PolyChallenger }

pub struct FrozenM0ProbabilityModelV1 {
    pub schema_version: String,
    pub model_version: String,
    pub model_kind: M0ModelKind,
    pub protocol_hash: String,
    pub trained_through_ms: i64,
    pub feature_specs: Vec<FrozenM0Feature>,
    pub coefficients: Vec<f64>,
    pub platt_intercept: f64,
    pub platt_slope: f64,
    pub training_summary: M0TrainingSummary,
}
```

Inference remains pure and does not inspect runtime files.

**Step 4: Run and verify GREEN**

```bash
cargo test --test ten_minute_m0_inference
```

Expected: PASS.

**Step 5: Commit**

```bash
git add src/alpha/ten_minute_m0_probability.rs src/alpha/mod.rs tests/ten_minute_m0_inference.rs
git commit -m "feat: add frozen M0 probability inference"
```

### Task 5: Chronological GAM Training And Platt Calibration

**Files:**
- Modify: `src/research/ten_minute_m0_probability.rs`
- Reuse: `src/research/ten_minute_fair_value.rs`
- Test: `tests/ten_minute_m0_training.rs`

**Step 1: Write failing training tests**

Construct ordered synthetic events and assert:

- 60/20/20 boundaries are event-grouped and chronological;
- no training timestamp reaches a calibration or sealed-OOS timestamp;
- the GAM learns a nonlinear U-shaped synthetic response;
- Platt uses calibration scores only;
- repeated training is byte-deterministic;
- M3/M5/M8 cannot reach the trainer.

```rust
assert!(split.train.last().unwrap().target_ms < split.calibration[0].target_ms);
assert!(split.calibration.last().unwrap().target_ms < split.sealed_oos[0].target_ms);
assert_eq!(artifact_a, artifact_b);
```

**Step 2: Run and verify RED**

```bash
cargo test --test ten_minute_m0_training
```

Expected: failure because the M0 trainer is not implemented.

**Step 3: Implement the minimal trainer**

Extract reusable deterministic optimizer helpers from
`src/research/ten_minute_fair_value.rs` only when required; do not duplicate
numerical logic. Freeze medians, scales, spline knots, category levels, split
boundaries, and volatility tertiles in the artifact/report. Refuse
non-convergence and non-finite values.

Fit Internal on all eligible training events. Fit Poly only on quote-eligible
events, while preserving the exact Internal event IDs used for later matched
comparison.

**Step 4: Run and verify GREEN**

```bash
cargo test --test ten_minute_m0_training
cargo test ten_minute_fair_value --lib
```

Expected: PASS.

**Step 5: Commit**

```bash
git add src/research/ten_minute_m0_probability.rs src/research/ten_minute_fair_value.rs tests/ten_minute_m0_training.rs
git commit -m "feat: train chronological M0 GAM probability models"
```

### Task 6: OOS Metrics, Slice Gates, And Matched Challenger Evidence

**Files:**
- Modify: `src/research/ten_minute_m0_probability.rs`
- Test: `tests/ten_minute_m0_validation.rs`

**Step 1: Write failing governance tests**

Cover each blocker independently:

- future events `<240`;
- span `<48h`;
- Asia/Europe/US `<50`;
- low/mid/high volatility `<50`;
- Brier not better than 0.25, base rate, or raw structural;
- Brier improvement bootstrap upper bound `>=0`;
- Log Loss not improved;
- ECE `>0.04`;
- invalid calibration slope/intercept;
- insufficient or miscalibrated high-confidence bands;
- direction, session, volatility, or missingness degradation;
- Poly comparison not based on identical event IDs.

Then create a fully passing synthetic future cohort and assert only that cohort
sets `FutureOosPassed`.

**Step 2: Run and verify RED**

```bash
cargo test --test ten_minute_m0_validation
```

Expected: failure because the validation state and gates do not exist.

**Step 3: Implement metrics and state**

Add serializable state/report types containing raw observations by event ID,
aggregate metrics, slice metrics, bootstrap deltas, readiness, and blockers.
Use deterministic event-level bootstrap seeds. Challenger comparison must
intersect event IDs first and compute both Internal and Poly metrics on that
intersection.

Do not cap probabilities or turn failure into `0.5`. Keep `research_probability`
and `future_oos_passed` as distinct states.

**Step 4: Run and verify GREEN**

```bash
cargo test --test ten_minute_m0_validation
```

Expected: PASS.

**Step 5: Commit**

```bash
git add src/research/ten_minute_m0_probability.rs tests/ten_minute_m0_validation.rs
git commit -m "feat: govern M0 probabilities with future OOS gates"
```

### Task 7: Atomic Artifact Persistence And Offline Training CLI

**Files:**
- Modify: `src/research/ten_minute_m0_probability.rs`
- Modify: `src/main/cli.rs`
- Modify: `src/main/dispatch.rs`
- Modify: `src/main/tests.rs`
- Test: `tests/ten_minute_m0_cli.rs`

**Step 1: Write failing persistence and command tests**

Add a CLI parser test for:

```text
trading_system ten-minute-m0-train --config config.yaml
```

Add filesystem tests proving successful JSON round trips, protocol validation,
atomic replacement, and preservation of the previous artifact when candidate
validation fails.

**Step 2: Run and verify RED**

```bash
cargo test --test ten_minute_m0_cli ten_minute_m0_train
```

Expected: failure because the subcommand and persistence API do not exist.

**Step 3: Implement the offline trainer command**

The command loads configured v4 markouts, builds the M0 dataset, trains both
candidate artifacts, prints dataset rejection counts and sealed-OOS metrics,
writes a validation report/state, and atomically promotes only structurally
valid research artifacts. It must never mutate Paper/Live configuration.

Support optional `--path`, `--internal-model`, `--poly-model`, and
`--validation-state` overrides for reproducible tests.

**Step 4: Run and verify GREEN**

```bash
cargo test --test ten_minute_m0_cli ten_minute_m0_train
```

Expected: PASS.

**Step 5: Commit**

```bash
git add src/research/ten_minute_m0_probability.rs src/main/cli.rs src/main/dispatch.rs src/main/tests.rs tests/ten_minute_m0_cli.rs
git commit -m "feat: add offline M0 probability trainer"
```

### Task 8: Main-Pipeline M0 Inference, Runtime Snapshot, And Prediction CSV

**Files:**
- Create: `src/app/ten_minute_m0_probability.rs`
- Modify: `src/app.rs`
- Modify: `src/app/bootstrap.rs`
- Modify: `src/app/scan.rs`
- Modify: `src/app/ten_minute_pricing.rs`
- Modify: `src/app/csv_writer.rs`
- Test: `tests/ten_minute_m0_runtime.rs`

**Step 1: Write failing runtime tests**

Prove:

- inference happens once for an accepted M0 event and never at M3/M5/M8;
- future-trained or protocol-mismatched models are unavailable with blockers;
- stale Poly disables only the challenger;
- unavailable order book leaves raw structural evidence but no Internal result;
- prediction CSV appends the v1 schema and rotates incompatible headers;
- runtime JSON replacement is atomic;
- write failure does not stop the existing ten-minute collector.

**Step 2: Run and verify RED**

```bash
cargo test --test ten_minute_m0_runtime
```

Expected: compile failure because runtime M0 inference is absent.

**Step 3: Implement narrow runtime integration**

Add an `M0ProbabilityRuntime` owned by `App`, initialized from configuration.
Call it from the same frozen context passed to `TenMinutePricingCollector`, after
valid M0 admission. It loads strictly prior artifacts, emits one typed snapshot,
and appends one prediction record. It does not own data feeds or settlement.

Snapshot failures are warnings and retain the previous readable file. Model
failures do not alter `TenMinutePricingCollector` behavior.

**Step 4: Run and verify GREEN**

```bash
cargo test --test ten_minute_m0_runtime
cargo test app::ten_minute_pricing --lib
```

Expected: PASS.

**Step 5: Commit**

```bash
git add src/app/ten_minute_m0_probability.rs src/app.rs src/app/bootstrap.rs src/app/scan.rs src/app/ten_minute_pricing.rs src/app/csv_writer.rs tests/ten_minute_m0_runtime.rs
git commit -m "feat: emit M0 probabilities from the main pipeline"
```

### Task 9: Standalone Read-Only Probability CLI

**Files:**
- Create: `src/app/ten_minute_m0_cli.rs`
- Modify: `src/app.rs`
- Modify: `src/main/cli.rs`
- Modify: `src/main/dispatch.rs`
- Modify: `src/main/tests.rs`
- Test: `tests/ten_minute_m0_cli.rs`

**Step 1: Write failing display and safety tests**

Add parser and formatting tests for:

```text
trading_system ten-minute-m0-probability --config config.yaml
```

Assert provisional, validated, stale Poly, missing model, and waiting-source
messages contain the approved Chinese labels. Assert the command path contains
no call to `app::run`, liquidity serve/start, process spawning, restart, or
supervisor logic.

**Step 2: Run and verify RED**

```bash
cargo test --test ten_minute_m0_cli ten_minute_m0_probability
```

Expected: failure because the monitor command does not exist.

**Step 3: Implement the read-only monitor**

Poll the configured runtime snapshot on a bounded interval. Render only M0
contract identity, Internal probability, optional Poly probability, model and
protocol version, OOS progress/metrics, data ages, and blockers. When the file is
missing print `等待主管道数据源`; when stale show age without restarting anything.

Add `--once` for deterministic tests and diagnostics, plus a configurable
`--interval-ms` defaulting to a human-readable refresh rate.

**Step 4: Run and verify GREEN**

```bash
cargo test --test ten_minute_m0_cli ten_minute_m0_probability
```

Expected: PASS.

**Step 5: Commit**

```bash
git add src/app/ten_minute_m0_cli.rs src/app.rs src/main/cli.rs src/main/dispatch.rs src/main/tests.rs tests/ten_minute_m0_cli.rs
git commit -m "feat: add standalone M0 probability monitor"
```

### Task 10: Launcher Script And No-Restart Regression

**Files:**
- Create: `scripts/start_ten_minute_m0_probability.sh`
- Modify: `tests/start_services_script.rs`
- Test: `tests/start_services_script.rs`

**Step 1: Write failing script tests**

Assert the launcher resolves the repository/config and executes only:

```text
target/release/trading_system ten-minute-m0-probability --config ...
```

Assert it does not contain `cargo build`, collector startup, `kill`, `pkill`,
restart counters, sleeps followed by relaunch, Liquidity Serve, or the main `run`
command.

**Step 2: Run and verify RED**

```bash
cargo test --test start_services_script ten_minute_m0
```

Expected: failure because the launcher is absent.

**Step 3: Implement the launcher**

Use the existing release binary, fail clearly if it is absent, accept an
optional config path, and `exec` the read-only CLI exactly once.

**Step 4: Run and verify GREEN**

```bash
cargo test --test start_services_script ten_minute_m0
bash -n scripts/start_ten_minute_m0_probability.sh
```

Expected: PASS.

**Step 5: Commit**

```bash
git add scripts/start_ten_minute_m0_probability.sh tests/start_services_script.rs
git commit -m "feat: launch read-only M0 probability CLI"
```

### Task 11: Real Dataset Dry Run And Evidence Report

**Files:**
- Create: `docs/operations/ten-minute-m0-probability.md`
- Generated but do not commit: configured `logs/ten_minute_m0_*_v1.json` and CSV
- Test: `tests/ten_minute_m0_cli.rs`

**Step 1: Add a failing smoke-test fixture**

Add a compact synthetic v4 markout fixture proving the trainer command can
produce structurally valid Internal/Poly candidates and a validation report
without claiming future-OOS approval.

**Step 2: Run and verify RED**

```bash
cargo test --test ten_minute_m0_cli trainer_smoke
```

Expected: failure until the end-to-end command path is complete.

**Step 3: Complete documentation and dry run**

Document:

- start the main research pipeline first;
- run `ten-minute-m0-train` manually;
- run the read-only monitor separately;
- interpret research, sealed OOS, and future OOS states;
- verify the CLI never starts services;
- archive/retrain procedure without deleting source samples.

Run the trainer against a copied or explicit read-only input path and explicit
temporary output paths so the live artifacts are not overwritten during
verification.

**Step 4: Verify the smoke test and inspect evidence**

```bash
cargo test --test ten_minute_m0_cli trainer_smoke
```

Expected: PASS; generated state remains Research/Shadow unless every future OOS
gate truly passes.

**Step 5: Commit**

```bash
git add docs/operations/ten-minute-m0-probability.md tests/ten_minute_m0_cli.rs
git commit -m "docs: operate and audit the M0 probability model"
```

### Task 12: Full Regression And Release Verification

**Files:**
- Modify only if tests reveal scoped regressions.

**Step 1: Run focused model and CLI tests**

```bash
cargo test --test ten_minute_m0_dataset
cargo test --test ten_minute_m0_features
cargo test --test ten_minute_m0_inference
cargo test --test ten_minute_m0_training
cargo test --test ten_minute_m0_validation
cargo test --test ten_minute_m0_runtime
cargo test --test ten_minute_m0_cli
cargo test --test start_services_script ten_minute_m0
```

Expected: PASS.

**Step 2: Verify formatting**

```bash
cargo fmt --check
```

Expected: exit 0 with no diff.

**Step 3: Run the complete test suite**

```bash
cargo test
```

Expected: PASS with no ignored new failures.

**Step 4: Build the release binary**

```bash
cargo build --release
```

Expected: PASS and `target/release/trading_system` exists.

**Step 5: Verify command help and read-only one-shot behavior**

```bash
target/release/trading_system ten-minute-m0-probability --help
target/release/trading_system ten-minute-m0-probability --config config.yaml --once
```

Expected: help lists only monitor options; one-shot either renders a valid
snapshot or reports `等待主管道数据源` and exits without starting processes.

**Step 6: Inspect the final diff**

```bash
git status --short
git diff main...HEAD --stat
git diff --check main...HEAD
```

Expected: only M0 probability model, CLI, configuration, tests, and approved
documentation changes.

**Step 7: Commit any final scoped corrections**

```bash
git add <only-scoped-files>
git commit -m "test: verify standalone M0 probability pipeline"
```

Do not claim that the probability model is validated merely because the code
and tests pass. Report the actual independent-event/OOS metrics separately from
software verification.
