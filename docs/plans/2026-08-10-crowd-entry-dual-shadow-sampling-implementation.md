# Crowd Entry Dual-Shadow Sampling Implementation Plan

> **For Claude:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task.

**Goal:** Collect independent, exactly settled v5/v6 Shadow samples and enforce probability-quality gates before any v6 model can be promoted.

**Architecture:** Add a research-only opportunity state engine beside the existing v5 lifecycle and v6 runtime controller. The engine owns model-specific first-ready freezes and same-frame comparison freezes, persists them independently, and registers versioned tasks with the existing settlement kernel. Dense joint frames remain training inputs; only immutable opportunity freezes become validation samples.

**Tech Stack:** Rust 2024, serde JSON/CSV, SQLite settlement kernel, Clap CLI, deterministic Monte Carlo, purged/nested walk-forward validation.

---

### Task 1: Correct effective-fold and independent-sample acceptance semantics

**Files:**
- Modify: `src/crowd_entry/joint_path_model.rs`
- Modify: `src/research/crowd_entry_joint_path/training.rs`
- Modify: `src/research/crowd_entry_joint_path/report.rs`
- Modify: `tests/crowd_entry_joint_path_training.rs`
- Modify: `tests/crowd_entry_joint_path_replay.rs`

**Step 1: Write the failing tests**

Add tests proving that four configured folds with calibrated predictions in only two folds report
`configured_fold_count = 4`, `effective_scored_fold_count = 2`, and cannot satisfy a four-fold gate.
Add a replay fixture containing repeated five-second rows from one `event_cluster_id` and prove it
counts as one independent event. Add coverage assertions for distinct days, sessions, and volatility
buckets.

```rust
assert_eq!(report.configured_fold_count, 4);
assert_eq!(report.validation.fold_count, 2);
assert_eq!(report.replay.coverage.independent_event_count, 1);
assert!(report.calibration.blockers.iter().any(|b| b.contains("effective scored folds")));
```

**Step 2: Run tests to verify RED**

Run:

```bash
cargo test --test crowd_entry_joint_path_training effective_scored_fold
cargo test --test crowd_entry_joint_path_replay independent_event
```

Expected: FAIL because configured/effective folds and independent-event coverage are not separate.

**Step 3: Implement the minimal semantics**

- Keep `JointPathValidationMetricsV1.fold_count` as the effective scored-fold count used by runtime
  acceptance.
- Add `configured_fold_count` to `JointPathTrainingReportV1`.
- Derive effective folds from `calibrated_prediction_count > 0`, not the fold configuration.
- Carry `event_cluster_id` into replay observations.
- Add a coverage summary with independent event count, distinct UTC days, session counts, volatility
  counts, and exact-pair count.
- Add explicit acceptance blockers; do not weaken existing Brier/log-loss gates.
- Add serde defaults needed to inspect older rejected research reports without making them eligible.

**Step 4: Run focused tests to verify GREEN**

Run:

```bash
cargo test --test crowd_entry_joint_path_training
cargo test --test crowd_entry_joint_path_replay
cargo test --test crowd_entry_joint_path_contract
```

Expected: PASS.

**Step 5: Commit**

```bash
git add src/crowd_entry/joint_path_model.rs src/research/crowd_entry_joint_path/training.rs src/research/crowd_entry_joint_path/report.rs tests/crowd_entry_joint_path_training.rs tests/crowd_entry_joint_path_replay.rs
git commit -m "fix: count effective crowd entry validation folds"
```

### Task 2: Expose depth cancellation and rapid-execution facts in liquidity snapshots

**Files:**
- Modify: `src/liquidity/microstructure.rs`
- Modify: `src/liquidity/engine/state.rs`
- Modify: `src/liquidity/engine/snapshot.rs`
- Modify: `src/liquidity/engine/mod.rs`
- Modify: `src/liquidity/service/contracts.rs`
- Modify: `src/liquidity/engine/tests.rs`
- Modify: `tests/microstructure_upgrade.rs`

**Step 1: Write the failing contract test**

Construct depth deltas containing bid pulling, ask refill, cancellation, and execution. Assert that a
snapshot exposes a backward-compatible optional summary rather than forcing missing values to zero.

```rust
let behavior = snapshot.snapshot.depth_behavior.expect("available summary");
assert_eq!(behavior.cancel_qty_est, 4.0);
assert_eq!(behavior.execute_qty_est, 2.0);
assert!(behavior.rapid_execution);
assert!(behavior.suspected_spoof_liquidity);
```

**Step 2: Run tests to verify RED**

Run: `cargo test --test microstructure_upgrade depth_behavior_snapshot`

Expected: FAIL because `LiquiditySnapshotPayloadV1` has no depth-behavior summary.

**Step 3: Implement a reusable fact structure**

- Add `DepthBehaviorSnapshotV1` with optional/finite quantities, pulling/refill counts, maximum churn
  and vacuum scores, rapid-execution flag, suspected-spoof flag, source window, and observation time.
- Retain the most recent completed behavior window in `LiquidityEngineState`.
- Copy it into `LiquidityEngineSnapshot` and `LiquiditySnapshotPayloadV1` with `#[serde(default)]`.
- Derive flags from documented depth-delta facts only; do not turn them into probability or Alpha
  decisions.

**Step 4: Run focused tests**

Run:

```bash
cargo test --test microstructure_upgrade
cargo test --test liquidity_wall
cargo test liquidity::engine::tests
```

Expected: PASS and legacy snapshot JSON still deserializes without the optional field.

**Step 5: Commit**

```bash
git add src/liquidity/microstructure.rs src/liquidity/engine/state.rs src/liquidity/engine/snapshot.rs src/liquidity/engine/mod.rs src/liquidity/service/contracts.rs src/liquidity/engine/tests.rs tests/microstructure_upgrade.rs
git commit -m "feat: expose liquidity cancellation behavior snapshots"
```

### Task 3: Define the neutral opportunity and dual-freeze state engine

**Files:**
- Create: `src/crowd_entry/dual_shadow.rs`
- Modify: `src/crowd_entry/mod.rs`
- Create: `tests/crowd_entry_dual_shadow_state.rs`

**Step 1: Write state-engine tests first**

Cover:

- one neutral opportunity per stable candidate episode;
- v6 Ready before v5 creates only a v6 first-ready freeze;
- later simultaneous Ready creates one common-timestamp pair using fresh probabilities from that frame;
- repeated five-second observations cannot replace freezes;
- expiry/handoff re-arms exactly once;
- NotReady has blockers and no probability;
- every target is exactly `signal_ts_ms + 600_000`.

```rust
assert_eq!(update.new_model_freezes.len(), 1);
assert!(update.new_comparison.is_none());
assert_eq!(engine.state().v6_first_ready.as_ref().unwrap().signal_ts_ms, 10_000);
assert_eq!(comparison.v5.signal_ts_ms, comparison.v6.signal_ts_ms);
assert_eq!(comparison.target_ts_ms, comparison.signal_ts_ms + 600_000);
```

**Step 2: Run RED**

Run: `cargo test --test crowd_entry_dual_shadow_state`

Expected: compile failure because the module and contracts do not exist.

**Step 3: Implement the minimal state engine**

Define versioned types for:

- `DualShadowOpportunityV1`;
- `ShadowModelKindV1::{V5,V6}`;
- model evaluation with Ready/NotReady and optional probability;
- immutable model-specific first-ready freeze;
- immutable same-frame comparison freeze;
- active/expired/handed-off state;
- stable opportunity, freeze, comparison, and settlement IDs.

The engine accepts already-computed model evaluations; it must not depend on runtime orchestration,
display code, or settlement storage.

**Step 4: Run GREEN**

Run: `cargo test --test crowd_entry_dual_shadow_state`

Expected: PASS.

**Step 5: Commit**

```bash
git add src/crowd_entry/dual_shadow.rs src/crowd_entry/mod.rs tests/crowd_entry_dual_shadow_state.rs
git commit -m "feat: add crowd entry dual shadow state engine"
```

### Task 4: Add isolated recorders and crash-safe state persistence

**Files:**
- Create: `src/crowd_entry/dual_shadow_recorder.rs`
- Modify: `src/crowd_entry/journal.rs`
- Modify: `src/crowd_entry/recorder.rs`
- Modify: `src/crowd_entry/mod.rs`
- Create: `tests/crowd_entry_dual_shadow_observability.rs`
- Modify: `tests/crowd_entry_forecast_process.rs`

**Step 1: Write failing recorder/recovery tests**

Assert versioned, isolated files for evaluations, first-ready freezes, common comparisons,
settlements, and runtime state. Reopen recorders and prove stable IDs prevent duplicates. Save an
active opportunity with all freezes, reopen the state store, and assert exact equality.

**Step 2: Run RED**

Run:

```bash
cargo test --test crowd_entry_dual_shadow_observability
cargo test --test crowd_entry_forecast_process dual_shadow
```

Expected: FAIL because the output layout and stores do not exist.

**Step 3: Implement append-only schemas and atomic state**

Add these output-owned paths:

- `dual_shadow_evaluations_v1.csv`;
- `dual_shadow_first_ready_v1.csv`;
- `dual_shadow_comparisons_v1.csv`;
- `dual_shadow_settlements_v1.csv`;
- `dual_shadow_runtime_state_v1.json`.

Evaluation rows include readiness/blockers, artifact state, raw/calibrated probabilities, latency,
session/volatility/data quality, and the optional depth-behavior facts from Task 2. Use
`RotateTimestampedLegacyExtensionOnMismatch`, atomic JSON replacement, and load existing IDs on
open.

**Step 4: Run GREEN**

Run:

```bash
cargo test --test crowd_entry_dual_shadow_observability
cargo test --test crowd_entry_forecast_process
```

Expected: PASS.

**Step 5: Commit**

```bash
git add src/crowd_entry/dual_shadow_recorder.rs src/crowd_entry/journal.rs src/crowd_entry/recorder.rs src/crowd_entry/mod.rs tests/crowd_entry_dual_shadow_observability.rs tests/crowd_entry_forecast_process.rs
git commit -m "feat: persist crowd entry dual shadow samples"
```

### Task 5: Register model-specific and paired freezes with the settlement kernel

**Files:**
- Modify: `src/crowd_entry/settlement.rs`
- Modify: `src/crowd_entry/dual_shadow_recorder.rs`
- Create: `tests/crowd_entry_dual_shadow_settlement.rs`
- Modify: `tests/settlement_end_to_end.rs`

**Step 1: Write failing exact-settlement tests**

Prove that:

- v5 and v6 first-ready freezes with different T0 values create separate tasks;
- a common comparison creates one payload containing both same-frame probabilities;
- every target is exactly T0+600 seconds;
- first post-boundary aggregate trade resolves the task;
- late/flat outcomes remain recorded but unscored;
- replay/delivery is idempotent after a simulated crash.

**Step 2: Run RED**

Run: `cargo test --test crowd_entry_dual_shadow_settlement`

Expected: FAIL because no dual-shadow adapter is registered.

**Step 3: Implement a versioned adapter**

Add a distinct adapter/payload/result version under the existing Crowd Entry settlement lane. The
payload carries the immutable freeze kind and one or two model probabilities. Resolution computes
event direction and a Brier score for every present probability using the same price protocol. Wire
delivery to `DualShadowRecorder` without changing the existing v5 or v6 adapters.

**Step 4: Run GREEN and kernel regression tests**

Run:

```bash
cargo test --test crowd_entry_dual_shadow_settlement
cargo test --test settlement_end_to_end
cargo test --test settlement_dispatcher
```

Expected: PASS.

**Step 5: Commit**

```bash
git add src/crowd_entry/settlement.rs src/crowd_entry/dual_shadow_recorder.rs tests/crowd_entry_dual_shadow_settlement.rs tests/settlement_end_to_end.rs
git commit -m "feat: settle crowd entry dual shadow freezes"
```

### Task 6: Integrate aligned v5/v6 evaluations into the Shadow runtime

**Files:**
- Modify: `src/config/crowd_entry.rs`
- Modify: `config.yaml`
- Modify: `src/crowd_entry/runtime.rs`
- Modify: `src/crowd_entry/runtime_probability.rs`
- Modify: `src/crowd_entry/recorder.rs`
- Modify: `src/crowd_entry/settlement.rs`
- Create: `tests/crowd_entry_dual_shadow_process.rs`
- Modify: `tests/crowd_entry_joint_path_lifecycle.rs`
- Modify: `tests/crowd_entry_forecast_process.rs`

**Step 1: Write process-boundary tests**

Assert:

- dual sampling starts only with `joint_path_mode=shadow` and `allow_paper=false`,
  `allow_live=false`;
- Paper or Live enabled fails before any network connection or file creation;
- a rejected but structurally valid v6 candidate is accepted only as research input and is labelled
  rejected in every row;
- v5 and v6 evaluations supplied for the same frame can create a paired freeze;
- no dual-shadow update releases a formal signal or mutates the legacy lifecycle;
- restart restores the opportunity before processing a new snapshot.

**Step 2: Run RED**

Run: `cargo test --test crowd_entry_dual_shadow_process`

Expected: FAIL because runtime orchestration has no dual sampler.

**Step 3: Implement the narrow orchestration boundary**

- Add `dual_shadow_sampling_enabled` and explicit pilot thresholds to Crowd Entry config, defaulting
  false for library compatibility and enabled in the research `config.yaml` only.
- Create the neutral opportunity after shared market readiness and structural-zone availability,
  before either model's probability gates.
- Feed v6 evaluations from the same joint frame and v5 estimates from the same snapshot timestamp
  into the state engine.
- Preserve v6 five-second evaluation attempts for readiness timing; generate a paired comparison
  only when both evaluations share the timestamp.
- Register new freezes, persist state after every transition, and clear only after settlement
  handoff/expiry.
- Keep existing Formal behavior fail-closed and existing v5 behavior unchanged outside the dual
  sampler.

**Step 4: Run focused runtime tests**

Run:

```bash
cargo test --test crowd_entry_dual_shadow_process
cargo test --test crowd_entry_forecast_process
cargo test --test crowd_entry_joint_path_lifecycle
cargo test crowd_entry::runtime::tests
```

Expected: PASS.

**Step 5: Commit**

```bash
git add src/config/crowd_entry.rs config.yaml src/crowd_entry/runtime.rs src/crowd_entry/runtime_probability.rs src/crowd_entry/recorder.rs src/crowd_entry/settlement.rs tests/crowd_entry_dual_shadow_process.rs tests/crowd_entry_joint_path_lifecycle.rs tests/crowd_entry_forecast_process.rs
git commit -m "feat: run aligned v5 v6 shadow sampling"
```

### Task 7: Add pilot health and independent-event reports

**Files:**
- Create: `src/research/crowd_entry_dual_shadow.rs`
- Modify: `src/research/mod.rs`
- Modify: `src/main/cli.rs`
- Modify: `src/main/dispatch.rs`
- Create: `tests/crowd_entry_dual_shadow_report.rs`

**Step 1: Write failing report tests**

Use fixtures with duplicates, restart replays, late settlements, mismatched timestamps, and missing
regimes. Assert that the report counts only timely unique freezes and emits every collection blocker.

Required fields include:

- unique opportunities and independent first-ready events;
- exact paired comparisons;
- duplicate, late, flat, and missing-settlement counts;
- v5/v6 readiness-delay p50/p95 and paired delay difference;
- daily, session, volatility, direction, and data-quality coverage;
- evaluation and settlement timeliness;
- raw/calibrated Brier, log loss, ECE, reliability bins, and confidence errors;
- 72-hour pilot health and 14-day promotion readiness.

**Step 2: Run RED**

Run: `cargo test --test crowd_entry_dual_shadow_report`

Expected: FAIL because the report command does not exist.

**Step 3: Implement loader, report, and CLI**

Add:

```text
crowd-entry-dual-shadow report \
  --input-dir logs/crowd_entry_forecast \
  --output artifacts/crowd_entry/dual_shadow_health_v1.json
```

The report is read-only, records source hashes and git commit, and never mutates model artifacts.

**Step 4: Run GREEN**

Run:

```bash
cargo test --test crowd_entry_dual_shadow_report
cargo test --bin trading_system crowd_entry_dual_shadow
```

Expected: PASS.

**Step 5: Commit**

```bash
git add src/research/crowd_entry_dual_shadow.rs src/research/mod.rs src/main/cli.rs src/main/dispatch.rs tests/crowd_entry_dual_shadow_report.rs
git commit -m "feat: report crowd entry dual shadow health"
```

### Task 8: Implement nested prior-only calibration selection

**Files:**
- Modify: `src/research/crowd_entry_joint_path/calibration.rs`
- Modify: `src/research/crowd_entry_joint_path/training.rs`
- Modify: `src/research/crowd_entry_joint_path/report.rs`
- Modify: `src/crowd_entry/joint_path_model.rs`
- Modify: `src/crowd_entry/runtime_probability.rs`
- Modify: `tests/crowd_entry_joint_path_training.rs`
- Modify: `tests/crowd_entry_joint_path_contract.rs`

**Step 1: Write failing nested-selection tests**

Create chronological synthetic folds where Platt worsens both metrics, Beta improves both, and a
later fold changes regime. Prove:

- current outer labels never enter selection;
- identity wins when every fitted calibrator is worse;
- Beta wins only on prior inner OOS evidence;
- old Platt artifacts remain deserializable;
- runtime applies the serialized method exactly.

**Step 2: Run RED**

Run:

```bash
cargo test --test crowd_entry_joint_path_training nested_calibration
cargo test --test crowd_entry_joint_path_contract calibration_method
```

Expected: FAIL because only unconditional Platt fitting exists.

**Step 3: Implement candidate calibration methods**

- Add an explicit method enum: Identity, Platt, Beta.
- Fit methods using inner prior-only folds and compare both Brier and log loss.
- Require a predeclared material improvement; otherwise select Identity.
- Persist method and parameters with backward-compatible defaults for old Platt artifacts.
- Include method, inner-fold evidence, training cutoff, and selection blockers in report/protocol hash.
- Do not fit or promote from the collection report until all data gates pass.

**Step 4: Run GREEN**

Run:

```bash
cargo test --test crowd_entry_joint_path_training
cargo test --test crowd_entry_joint_path_contract
cargo test --test crowd_entry_joint_path_replay
```

Expected: PASS.

**Step 5: Commit**

```bash
git add src/research/crowd_entry_joint_path/calibration.rs src/research/crowd_entry_joint_path/training.rs src/research/crowd_entry_joint_path/report.rs src/crowd_entry/joint_path_model.rs src/crowd_entry/runtime_probability.rs tests/crowd_entry_joint_path_training.rs tests/crowd_entry_joint_path_contract.rs
git commit -m "feat: select crowd entry calibration out of sample"
```

### Task 9: Verify the 72-hour pilot launch path without starting formal execution

**Files:**
- Modify only files required by failures from Tasks 1–8.
- Generate after implementation: `artifacts/crowd_entry/dual_shadow_health_v1.json`

**Step 1: Run all focused tests**

```bash
cargo fmt --check
cargo test --test crowd_entry_dual_shadow_state
cargo test --test crowd_entry_dual_shadow_observability
cargo test --test crowd_entry_dual_shadow_settlement
cargo test --test crowd_entry_dual_shadow_process
cargo test --test crowd_entry_dual_shadow_report
cargo test --test crowd_entry_joint_path_contract
cargo test --test crowd_entry_joint_path_training
cargo test --test crowd_entry_joint_path_replay
cargo test --test crowd_entry_forecast_process
cargo test --test microstructure_upgrade
```

Expected: PASS.

**Step 2: Run regression and release checks**

```bash
cargo test crowd_entry::
cargo test
cargo build --release
git diff --check
```

Expected: PASS; large historical research tests may remain explicitly ignored.

**Step 3: Run a bounded local smoke session**

With the local liquidity service healthy, run the existing standalone research process against a
temporary output directory:

```bash
target/release/trading_system crowd-entry-forecast \
  --config config.yaml \
  --liquidity-url http://127.0.0.1:8787/v1/liquidity/snapshot \
  --output-dir /private/tmp/crowd_entry_dual_shadow_smoke
```

Stop after at least one five-second frame and one evaluation attempt. Confirm versioned files exist,
Paper/Live remain disabled, no formal signal was released, and restart does not duplicate IDs.

**Step 4: Generate the first health report**

```bash
target/release/trading_system crowd-entry-dual-shadow report \
  --input-dir /private/tmp/crowd_entry_dual_shadow_smoke \
  --output artifacts/crowd_entry/dual_shadow_health_v1.json
```

Expected: a valid but insufficient-data report naming every unmet 72-hour/14-day gate.

**Step 5: Final review and commit**

Use `superpowers:requesting-code-review`, address Critical/Important findings with
`superpowers:receiving-code-review`, then:

```bash
git add artifacts/crowd_entry/dual_shadow_health_v1.json
git commit -m "research: record crowd entry dual shadow pilot health"
git status --short
git log --oneline -12
```

Do not commit raw runtime CSVs or a rejected/promoted model artifact. Explicitly report that
Paper/Live execution behavior did not change.
