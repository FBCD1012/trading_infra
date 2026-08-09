# Crowd Entry Joint-Path Monte Carlo v6 Implementation Plan

> **For Claude:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task.

**Goal:** Replace Crowd Entry v5's independently sampled path model with a historically conditioned joint-path simulator, purged walk-forward calibration, and first-ready five-second research signal freeze.

**Architecture:** Keep v5 readable and runnable as the comparison baseline. Add a shared v6 frame/artifact contract, an offline research pipeline that builds and validates the artifact, and a separate runtime simulator that consumes the accepted artifact. Activate v6 in shadow mode first; only `v6_formal` may change the research freeze lifecycle, and paper/live execution remains disabled.

**Tech Stack:** Rust 2024, serde/serde_json, SHA-256, clap, anyhow, chrono, buffered standard-library CSV I/O, the existing deterministic RNG pattern, and the existing Crowd Entry runtime/liquidity snapshot contracts.

---

## Preflight: Protect the Existing Working Tree

The current workspace contains user-owned changes in Crowd Entry, liquidity, scripts, and tests. Several overlap this plan. Before implementation:

1. Run `git status --short` and save the output in the task notes.
2. Do not stash, reset, clean, or overwrite those changes.
3. Ask the user to checkpoint the overlapping work, or obtain explicit approval for the exact integration approach.
4. Create a dedicated `codex/` worktree only after the required baseline commit is identifiable.
5. Re-run the focused baseline tests before the first v6 edit.

Baseline commands:

```bash
cargo test --test crowd_entry_calibration
cargo test --test crowd_entry_forecast_process
cargo test crowd_entry::signal_lifecycle
```

Expected: all baseline tests pass, or every pre-existing failure is recorded before v6 work begins.

### Task 1: Define the v6 joint frame and artifact contract

**Files:**

- Create: `src/crowd_entry/joint_path.rs`
- Create: `src/crowd_entry/joint_path_model.rs`
- Modify: `src/crowd_entry/mod.rs`
- Test: `tests/crowd_entry_joint_path_contract.rs`

**Step 1: Write the failing serialization and compatibility tests**

Add tests covering:

```rust
#[test]
fn joint_frame_rejects_non_finite_required_features() {
    let frame = valid_frame().with_log_return_5s(f64::NAN);
    assert!(frame.validate().is_err());
}

#[test]
fn artifact_round_trip_preserves_protocol_identity() {
    let artifact = accepted_artifact_fixture();
    let json = serde_json::to_vec(&artifact).unwrap();
    let restored: CrowdEntryJointPathArtifactV1 = serde_json::from_slice(&json).unwrap();
    assert_eq!(restored.artifact_id, artifact.artifact_id);
    assert_eq!(restored.protocol_version, JOINT_PATH_PROTOCOL_VERSION);
}

#[test]
fn incompatible_schema_fails_closed() {
    let mut artifact = accepted_artifact_fixture();
    artifact.frame_schema_version = "future-schema".into();
    assert!(artifact.validate_for_runtime(1_800_000_000_000).is_err());
}
```

**Step 2: Run the contract test to verify RED**

Run: `cargo test --test crowd_entry_joint_path_contract`

Expected: compilation fails because the v6 types and constants do not exist.

**Step 3: Implement the minimum shared types**

Define:

```rust
pub const JOINT_FRAME_SCHEMA_VERSION: &str = "crowd_entry_joint_frame.v1";
pub const JOINT_PATH_PROTOCOL_VERSION: &str = "crowd_entry_joint_path_mc.v6";

pub struct JointMarketFrameV1 { /* timestamp, price, return, flow, depth, vol, quality */ }
pub struct JointPathFeatureSpecV1 { /* ordered names, centers, scales, weights */ }
pub struct JointPathBlockV1 { /* frame indexes and contiguous return/state deltas */ }
pub struct CrowdEntryJointPathArtifactV1 { /* identity, cutoff, blocks, calibrator, metrics */ }
pub enum JointPathCalibrationStateV1 { Accepted, Rejected, InsufficientData }
```

Required fields must validate as finite and ordered. Optional OI/liquidation fields stay `Option<f64>` and are excluded from the initial feature spec. Structural artifact validation must check version, protocol hash, cutoff, feature vector lengths, and block bounds. A separate formal-runtime validation must additionally require accepted calibration and a non-expired artifact, so rejected candidate artifacts remain inspectable.

**Step 4: Run the contract tests to verify GREEN**

Run: `cargo test --test crowd_entry_joint_path_contract`

Expected: all contract tests pass.

**Step 5: Commit**

```bash
git add src/crowd_entry/joint_path.rs src/crowd_entry/joint_path_model.rs src/crowd_entry/mod.rs tests/crowd_entry_joint_path_contract.rs
git commit -m "feat: define crowd entry joint-path v6 contract"
```

### Task 2: Assemble leak-free five-second historical frames

**Files:**

- Create: `src/research/crowd_entry_joint_path/mod.rs`
- Create: `src/research/crowd_entry_joint_path/dataset.rs`
- Modify: `src/research/mod.rs`
- Test: `tests/crowd_entry_joint_path_dataset.rs`

**Step 1: Write failing continuity, deduplication, and join tests**

Use small CSV fixtures generated inside the tests. Prove that:

```rust
#[test]
fn keeps_only_one_periodic_frame_per_five_second_slot() { /* duplicate event row is removed */ }

#[test]
fn breaks_sequences_at_restart_or_time_gap() { /* 20s gap cannot form one block */ }

#[test]
fn joins_ten_minute_target_by_observation_id() { /* exact ID, not nearest future row */ }

#[test]
fn optional_oi_and_liquidation_are_missing_not_zero() { /* None remains None */ }
```

**Step 2: Run the dataset test to verify RED**

Run: `cargo test --test crowd_entry_joint_path_dataset`

Expected: compilation fails because `build_joint_frame_dataset` is absent.

**Step 3: Implement a streaming dataset builder**

Parse only required CSV columns, sort/check timestamps within each run, select periodic 5-second observations, join the 600-second markout by `observation_id`, and assign a stable sequence ID. Do not load the 135 MB markout file multiple times. Return a dataset summary containing kept, duplicate, broken-sequence, invalid-quality, and missing-target counts.

The implementation must not derive any feature using rows after `frame.end_ts_ms`. Add a helper that exposes the exact feature cutoff for tests.

**Step 4: Run focused tests and a real-file dry read**

Run:

```bash
cargo test --test crowd_entry_joint_path_dataset
cargo test research::crowd_entry_joint_path::dataset
```

Expected: tests pass; a test-only bounded loader reads the first real sequence without panicking when the repository log exists.

**Step 5: Commit**

```bash
git add src/research/crowd_entry_joint_path src/research/mod.rs tests/crowd_entry_joint_path_dataset.rs
git commit -m "feat: build crowd entry joint-frame dataset"
```

### Task 3: Implement purged walk-forward folds

**Files:**

- Create: `src/research/crowd_entry_joint_path/walk_forward.rs`
- Test: `tests/crowd_entry_joint_path_walk_forward.rs`

**Step 1: Write the leakage tests first**

```rust
#[test]
fn validation_targets_are_embargoed_from_training() {
    let folds = build_purged_walk_forward(&fixture_events(), 600_000, 4).unwrap();
    for fold in folds {
        assert!(fold.training.iter().all(|train| {
            fold.validation.iter().all(|valid| train.target_ts_ms < valid.signal_ts_ms - 600_000)
        }));
    }
}

#[test]
fn event_cluster_never_crosses_fold_boundary() { /* all cluster IDs stay on one side */ }
```

Also test ascending time order, minimum fold counts, insufficient-data errors, and repeatability.

**Step 2: Run the walk-forward test to verify RED**

Run: `cargo test --test crowd_entry_joint_path_walk_forward`

Expected: compilation fails because the splitter does not exist.

**Step 3: Implement the splitter**

Build expanding-window folds. Group samples by run/event cluster before splitting, apply a 600-second purge plus the maximum block length, and record exact training/validation time bounds in each fold. Never shuffle time order.

**Step 4: Verify GREEN**

Run: `cargo test --test crowd_entry_joint_path_walk_forward`

Expected: all leakage and boundary tests pass.

**Step 5: Commit**

```bash
git add src/research/crowd_entry_joint_path/walk_forward.rs tests/crowd_entry_joint_path_walk_forward.rs
git commit -m "feat: add purged crowd entry walk-forward folds"
```

### Task 4: Implement the deterministic moving-block simulator

**Files:**

- Create: `src/crowd_entry/joint_path_monte_carlo.rs`
- Modify: `src/crowd_entry/mod.rs`
- Test: `tests/crowd_entry_joint_path_monte_carlo.rs`

**Step 1: Write behavioral tests before simulator code**

```rust
#[test]
fn samples_contiguous_joint_blocks_instead_of_independent_columns() { /* sampled frame IDs remain contiguous */ }

#[test]
fn same_artifact_state_and_seed_are_bit_reproducible() { /* counts and p_up equal */ }

#[test]
fn future_blocks_past_training_cutoff_are_never_selected() { /* poison block is unreachable */ }

#[test]
fn insufficient_effective_neighbors_returns_not_ready() { /* no 50/50 fallback */ }
```

Add synthetic regimes where historically aligned buy-flow blocks raise terminal price and sell-flow blocks lower it. The test must inspect selected block IDs so it cannot pass through an artificial drift term.

**Step 2: Run the simulator test to verify RED**

Run: `cargo test --test crowd_entry_joint_path_monte_carlo`

Expected: compilation fails because `simulate_joint_paths` is absent.

**Step 3: Implement state matching and block stitching**

Implement:

```rust
pub fn simulate_joint_paths(
    artifact: &CrowdEntryJointPathArtifactV1,
    state: &JointMarketFrameV1,
    config: JointPathSimulationConfig,
    seed: u64,
) -> anyhow::Result<JointPathEstimateV1>;
```

Use artifact normalization and weighted distance, deterministic nearest-neighbor ordering, weighted random anchor selection, 6-12-frame blocks, and state-conditioned restitching until 120 steps. Report UP, DOWN, tie, invalid path, unique neighbor, and effective sample counts plus elapsed computation time.

Do not call v5 drift, impact, absorption, resilience, buy-mark, sell-mark, or residual samplers. Do not clamp the terminal probability except for numeric normalization to `[0, 1]` after integer path counting.

**Step 4: Verify deterministic behavior and boundaries**

Run:

```bash
cargo test --test crowd_entry_joint_path_monte_carlo
cargo test crowd_entry::joint_path_monte_carlo
```

Expected: all tests pass; repeated runs produce identical integer counts.

**Step 5: Commit**

```bash
git add src/crowd_entry/joint_path_monte_carlo.rs src/crowd_entry/mod.rs tests/crowd_entry_joint_path_monte_carlo.rs
git commit -m "feat: simulate deterministic crowd entry joint paths"
```

### Task 5: Train, calibrate, and accept the artifact offline

**Files:**

- Create: `src/research/crowd_entry_joint_path/training.rs`
- Create: `src/research/crowd_entry_joint_path/calibration.rs`
- Create: `src/research/crowd_entry_joint_path/report.rs`
- Test: `tests/crowd_entry_joint_path_training.rs`

**Step 1: Write failing out-of-sample calibration tests**

Cover:

```rust
#[test]
fn calibrator_is_fit_only_from_prior_fold_predictions() { /* fold N labels never fit fold N */ }

#[test]
fn rejected_calibrator_cannot_mark_artifact_accepted() { /* worsened log loss fails */ }

#[test]
fn accepted_calibration_must_not_worsen_either_metric() { /* Brier and log loss */ }

#[test]
fn artifact_id_changes_when_training_cutoff_or_protocol_changes() { /* provenance bound */ }
```

**Step 2: Run the training test to verify RED**

Run: `cargo test --test crowd_entry_joint_path_training`

Expected: compilation fails because the trainer and report types are absent.

**Step 3: Implement training without validation leakage**

For each fold, build its block reservoir only from training sequences, run v6 on validation states, and persist raw predictions. Fit the calibrator from completed prior-fold out-of-sample predictions, then score it on the next fold. Aggregate Brier, log loss, reliability bins, direction balance, extreme-error rate, regime slices, and confidence intervals.

The final artifact may be `Accepted` only when the configured minimum folds/events are present, calibrated Brier and log loss both beat v5 on identical timestamps, calibrated Brier is below 0.25, neither calibrated metric is worse than raw, and at least one improves by the configured material threshold. Store every failed gate as a blocker in the report.

**Step 4: Verify metrics and rejection paths**

Run:

```bash
cargo test --test crowd_entry_joint_path_training
cargo test research::crowd_entry_joint_path
```

Expected: all tests pass, including intentionally poor models that remain rejected.

**Step 5: Commit**

```bash
git add src/research/crowd_entry_joint_path tests/crowd_entry_joint_path_training.rs
git commit -m "feat: train and validate crowd entry v6 artifacts"
```

### Task 6: Add build and validate CLI commands

**Files:**

- Modify: `src/main/cli.rs`
- Modify: `src/main/dispatch.rs`
- Modify: `src/main.rs`
- Modify: `src/main/tests.rs`
- Test: `tests/crowd_entry_joint_path_cli.rs`

**Step 1: Write failing CLI parsing and fail-closed tests**

Specify:

```text
trading_system crowd-entry-joint-path build \
  --states logs/microstructure_state_samples_v4.csv \
  --markouts logs/microstructure_markouts_v4.csv \
  --v5-samples logs/crowd_entry_probability_v1/probability_analysis_samples_v1.csv \
  --candidate-artifact artifacts/crowd_entry/candidates/joint_path_v6.json \
  --promoted-artifact artifacts/crowd_entry/joint_path_v6.json \
  --report artifacts/crowd_entry/joint_path_v6_report.json

trading_system crowd-entry-joint-path validate \
  --artifact artifacts/crowd_entry/candidates/joint_path_v6.json
```

Tests must prove missing files and identical input/output paths fail without partial output. A rejected candidate must still be readable and report its blockers, but it must return non-zero from `validate` and must not overwrite the promoted runtime artifact.

**Step 2: Run the CLI test to verify RED**

Run: `cargo test --test crowd_entry_joint_path_cli`

Expected: command parsing fails because the subcommand is absent.

**Step 3: Implement command dispatch and atomic publication**

Add `CrowdEntryJointPathCommand::{Build, Validate}`. Build always writes the candidate artifact and report through same-directory temporary files, validates both, then renames them atomically. It publishes the promoted runtime artifact only when the candidate is accepted. Validate prints protocol, artifact ID, cutoff, folds, raw/calibrated/v5 metrics, acceptance state, and blockers.

**Step 4: Verify CLI behavior**

Run:

```bash
cargo test --test crowd_entry_joint_path_cli
cargo test --bin trading_system main::tests
```

Expected: all CLI tests pass and rejected artifacts return a non-zero status.

**Step 5: Commit**

```bash
git add src/main/cli.rs src/main/dispatch.rs src/main.rs src/main/tests.rs tests/crowd_entry_joint_path_cli.rs
git commit -m "feat: add crowd entry v6 research commands"
```

### Task 7: Map live liquidity snapshots to the shared frame schema

**Files:**

- Create: `src/crowd_entry/joint_path_input.rs`
- Create: `src/crowd_entry/joint_path_frame_recorder.rs`
- Modify: `src/crowd_entry/mod.rs`
- Modify: `src/crowd_entry/recorder.rs`
- Modify: `src/crowd_entry/runtime.rs`
- Test: `tests/crowd_entry_joint_path_input.rs`

**Step 1: Write failing training/live parity tests**

```rust
#[test]
fn live_and_historical_adapters_produce_same_feature_order() { /* fixed fixture */ }

#[test]
fn stale_book_or_trade_data_returns_not_ready() { /* no partial frame */ }

#[test]
fn absent_optional_oi_does_not_become_zero() { /* remains None */ }
```

Also test that exactly one completed frame is recorded per 5-second slot and that restart gaps create a new sequence ID.

**Step 2: Run the input test to verify RED**

Run: `cargo test --test crowd_entry_joint_path_input`

Expected: compilation fails because the live adapter does not exist.

**Step 3: Implement the adapter and versioned recorder**

Construct frames only from liquidity facts already exposed by the snapshot and recent-trade reservoir. Keep calculations in Crowd Entry feature/input code, not in the liquidity service. Write `joint_market_frames_v1.csv` with an exact schema version and no mixed legacy rows.

**Step 4: Verify parity and recorder behavior**

Run:

```bash
cargo test --test crowd_entry_joint_path_input
cargo test crowd_entry::joint_path_input
```

Expected: all tests pass; optional unsupported features stay absent.

**Step 5: Commit**

```bash
git add src/crowd_entry/joint_path_input.rs src/crowd_entry/joint_path_frame_recorder.rs src/crowd_entry/mod.rs src/crowd_entry/recorder.rs src/crowd_entry/runtime.rs tests/crowd_entry_joint_path_input.rs
git commit -m "feat: record live crowd entry joint frames"
```

### Task 8: Integrate shadow mode and first-ready v6 freeze

**Files:**

- Modify: `src/config/crowd_entry.rs`
- Modify: `src/config/tests.rs`
- Modify: `config.yaml`
- Modify: `src/crowd_entry/runtime.rs`
- Modify: `src/crowd_entry/runtime_probability.rs`
- Modify: `src/crowd_entry/signal_lifecycle.rs`
- Test: `tests/crowd_entry_joint_path_lifecycle.rs`

**Step 1: Write failing mode and lifecycle tests**

Introduce `joint_path_mode = off | shadow | formal`, defaulting to `shadow`. Prove:

```rust
#[test]
fn shadow_estimate_never_releases_a_formal_signal() { /* observability only */ }

#[test]
fn accepted_v6_freezes_on_first_ready_evaluation() { /* no 60s transmission */ }

#[test]
fn exact_half_probability_remains_pending_until_next_tick() { /* tie */ }

#[test]
fn missing_or_rejected_artifact_fails_closed_without_v5_fallback() { /* formal mode */ }

#[test]
fn frozen_payload_keeps_original_probability_seed_artifact_and_t_plus_600() { /* immutable */ }
```

Add a test where market transmission is false, probability gap is below 0.08, conservative CI is below 0.55, and batch agreement is below 0.80; an otherwise ready v6 formal estimate must still freeze.

**Step 2: Run lifecycle tests to verify RED**

Run: `cargo test --test crowd_entry_joint_path_lifecycle`

Expected: compilation or assertions fail because v5 gates still control release.

**Step 3: Add a protocol-specific release path**

Keep v5 lifecycle behavior intact for historical comparison. Add a v6 branch whose only gates are input freshness, frame validity, compatible accepted artifact, sufficient neighbors/paths/effective sample size, completed calibration, and non-tie probability. Formal direction is the calibrated side above 0.5.

Load the artifact once at startup and validate it before entering formal mode. Derive the deterministic seed from protocol, artifact, candidate, and evaluation time. Freeze the complete v6 payload and set the target to exactly `signal_ts_ms + 600_000`.

**Step 4: Verify early release and unchanged execution safety**

Run:

```bash
cargo test --test crowd_entry_joint_path_lifecycle
cargo test crowd_entry::signal_lifecycle
cargo test --test crowd_entry_forecast_process
```

Expected: v6 formal freezes on the first ready 5-second evaluation; shadow never freezes; `allow_paper` and `allow_live` remain false and are not bypassed.

**Step 5: Commit**

```bash
git add src/config/crowd_entry.rs src/config/tests.rs config.yaml src/crowd_entry/runtime.rs src/crowd_entry/runtime_probability.rs src/crowd_entry/signal_lifecycle.rs tests/crowd_entry_joint_path_lifecycle.rs
git commit -m "feat: freeze accepted crowd entry v6 signals immediately"
```

### Task 9: Version recording, display, recovery, and settlement semantics

**Files:**

- Create: `src/crowd_entry/joint_path_recorder.rs`
- Modify: `src/crowd_entry/recorder.rs`
- Modify: `src/crowd_entry/display.rs`
- Modify: `src/crowd_entry/settlement.rs`
- Modify: `src/crowd_entry/journal.rs`
- Modify: `src/crowd_entry/runtime.rs`
- Test: `tests/crowd_entry_joint_path_observability.rs`

**Step 1: Write failing schema and wording tests**

Require the freeze and settlement output to contain raw/calibrated probabilities, accepted OOS status, artifact ID/cutoff, effective neighbors, valid paths, latency, T0, T0+600, and immutable seed. Require settlement wording:

```text
[结算] 17:55:23–18:05:23 · 预测 UP 58.0% · 实际 UP · 预测正确
概率评分 Brier 0.1764（越低越好；单次结果不是“误差百分比”）
```

The exact numeric fixture must use `(0.58 - 1.0)^2 = 0.1764`. Assert that v6 output does not contain the ambiguous label `概率误差`.

Add round-trip recovery tests proving restart keeps the original artifact ID, probability, seed, signal timestamp, and target timestamp.

**Step 2: Run observability tests to verify RED**

Run: `cargo test --test crowd_entry_joint_path_observability`

Expected: missing v6 fields and wording cause failures.

**Step 3: Implement new versioned records and clear display**

Write v6 estimates and settlements to new schema/version files. Continue deserializing legacy v5 rows, but never append a v6 row to a legacy CSV header. Replace only the v6 ambiguous settlement label; preserve any already-correct legacy compatibility tests as appropriate.

**Step 4: Verify records, display, and exact settlement timing**

Run:

```bash
cargo test --test crowd_entry_joint_path_observability
cargo test crowd_entry::display
cargo test crowd_entry::settlement
cargo test --test crowd_entry_forecast_process
```

Expected: all tests pass and the displayed Brier fixture is 0.1764.

**Step 5: Commit**

```bash
git add src/crowd_entry/joint_path_recorder.rs src/crowd_entry/recorder.rs src/crowd_entry/display.rs src/crowd_entry/settlement.rs src/crowd_entry/journal.rs src/crowd_entry/runtime.rs tests/crowd_entry_joint_path_observability.rs
git commit -m "feat: expose auditable crowd entry v6 probabilities"
```

### Task 10: Run the same-timestamp v5/v6 replay and produce the acceptance report

**Files:**

- Modify: `src/research/crowd_entry_joint_path/report.rs`
- Create: `tests/crowd_entry_joint_path_replay.rs`
- Generate: `artifacts/crowd_entry/joint_path_v6_report.json`
- Generate: `artifacts/crowd_entry/candidates/joint_path_v6.json`
- Generate only if accepted: `artifacts/crowd_entry/joint_path_v6.json`

**Step 1: Write the failing comparison tests**

Prove the report joins v5 and v6 by identical signal/target timestamps, rejects target mismatches, reports a 0.25 baseline, includes fold/regime/direction slices, and refuses promotion when any hard criterion fails.

**Step 2: Run replay tests to verify RED**

Run: `cargo test --test crowd_entry_joint_path_replay`

Expected: assertions fail until comparison and promotion blockers are implemented.

**Step 3: Implement the report and run the real historical build**

Build with a fixed seed and record the command, wall-clock time, artifact hash, source data hashes, and git commit. The report must include:

- raw and calibrated v6 Brier/log loss;
- v5 Brier/log loss on the exact same rows;
- 0.5 baseline Brier;
- reliability bins and expected calibration error;
- wrong predictions at `>= 0.65`, `>= 0.75`, and `>= 0.90` confidence;
- UP/DOWN, volatility, session, and data-quality slices;
- effective neighbor/path distributions;
- projected p50/p95 model-ready-to-freeze delay;
- every acceptance blocker.

Do not mark the artifact accepted if the current historical sample is insufficient. A rejected report is a valid implementation result.

**Step 4: Verify tests and inspect the report**

Run:

```bash
cargo test --test crowd_entry_joint_path_replay
cargo run --release -- crowd-entry-joint-path validate --artifact artifacts/crowd_entry/candidates/joint_path_v6.json
```

Expected: tests pass. Validation succeeds only for an accepted artifact; otherwise it returns non-zero and names the blockers.

**Step 5: Commit code and the report separately**

```bash
git add src/research/crowd_entry_joint_path/report.rs tests/crowd_entry_joint_path_replay.rs
git commit -m "feat: compare crowd entry v6 against v5"

git add artifacts/crowd_entry/joint_path_v6_report.json
git commit -m "research: record crowd entry v6 validation"
```

Do not commit the potentially large candidate reservoir by default. Only add `artifacts/crowd_entry/joint_path_v6.json` if the report says `Accepted`, all source/hash metadata is present, and repository artifact policy permits the file size.

### Task 11: Full verification and handoff

**Files:**

- Modify only files required by failures caused by v6.
- Do not opportunistically reformat or clean unrelated user changes.

**Step 1: Run formatting and focused v6 tests**

```bash
cargo fmt --check
cargo test --test crowd_entry_joint_path_contract
cargo test --test crowd_entry_joint_path_dataset
cargo test --test crowd_entry_joint_path_walk_forward
cargo test --test crowd_entry_joint_path_monte_carlo
cargo test --test crowd_entry_joint_path_training
cargo test --test crowd_entry_joint_path_cli
cargo test --test crowd_entry_joint_path_input
cargo test --test crowd_entry_joint_path_lifecycle
cargo test --test crowd_entry_joint_path_observability
cargo test --test crowd_entry_joint_path_replay
```

Expected: every command exits zero.

**Step 2: Run regression and full-suite checks**

```bash
cargo test --test crowd_entry_calibration
cargo test --test crowd_entry_forecast_process
cargo test crowd_entry::
cargo test
cargo build --release
```

Expected: all tests and the release build pass. If a command requires local loopback permissions, rerun the identical command with the approved escalation rather than changing the test.

**Step 3: Inspect the final diff and behavior boundaries**

Run:

```bash
git diff --check
git status --short
git log --oneline -12
```

Confirm:

- no user-owned unrelated file was staged or reverted;
- v5 persisted records still deserialize;
- v6 formal mode fails closed without an accepted artifact;
- paper/live behavior remains disabled and unchanged;
- shadow mode records v6 without releasing signals;
- no manual probability cap, shrink, drift, absorption, or independent mark sampling exists in v6;
- `T0 + 600 seconds` remains exact across restart.

**Step 4: Request code review**

Use the `superpowers:requesting-code-review` skill and address findings with `superpowers:receiving-code-review` before claiming completion.

**Step 5: Final handoff**

Report the exact test commands and outcomes, artifact acceptance/rejection, sample sizes, OOS metrics, signal-delay distribution, changed strategy behavior, and the explicit statement: paper/live execution behavior did not change.
