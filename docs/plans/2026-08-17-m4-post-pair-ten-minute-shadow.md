# M4 Post-Pair Ten-Minute Shadow Implementation Plan

> **For Claude:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task.

**Goal:** Train and run an isolated M4 research model that activates only after frozen M2 and M3 predictions exist, freezes the M3 snapshot price as a new strike, and settles exactly 600 seconds later.

**Architecture:** Build a leakage-safe historical dataset from previously emitted M2/M3 future-OOS probabilities and causal pricing samples, then select a small regularized meta-model through chronological development folds and one sealed holdout. Add an independent M4 state engine that reads raw pricing and microstructure streams, computes its own frozen phase predictions, activates the post-pair model at M3, settles from timely `AggTradeLast`, and writes only versioned non-actionable research artifacts.

**Tech Stack:** Rust, Clap, Serde/JSON, CSV parsing helpers, SHA-256 identities, atomic durable JSON, Bash single-instance launcher, Cargo integration tests.

---

### Task 1: Materialize the leakage-safe post-pair dataset

**Files:**
- Create: `src/research/ten_minute_m4/post_pair_dataset.rs`
- Modify: `src/research/ten_minute_m4/mod.rs`
- Test: `tests/ten_minute_m4_post_pair_dataset.rs`

**Step 1: Write the failing dataset tests**

Cover these behaviors with small temporary CSV fixtures:

```rust
#[test]
fn post_pair_label_starts_at_m3_and_settles_600_seconds_later() {
    let dataset = build_fixture_dataset();
    let row = &dataset.rows[0];
    assert_eq!(row.target_settlement_ms, row.activated_at_ms + 600_000);
    assert_eq!(row.strike_price, 64_000.0);
    assert_eq!(row.settlement_price, 64_100.0);
    assert!(row.actual_up);
}

#[test]
fn post_pair_dataset_requires_all_frozen_oos_probabilities() {
    // Remove the M3 row and assert that the event is excluded with a stable reason.
}

#[test]
fn post_pair_dataset_rejects_late_or_flat_labels() {
    // A target sample over five seconds late and an exactly flat price are excluded.
}
```

The persisted row must contain the event id, all three frozen phase probabilities, activation/settlement timestamps and prices, label, source row ids, session, volatility regime, and `actionable=false`.

**Step 2: Run the test and verify RED**

Run:

```bash
cargo test --test ten_minute_m4_post_pair_dataset
```

Expected: FAIL because the post-pair dataset module and public API do not exist.

**Step 3: Implement the minimal dataset builder**

Add:

```rust
pub const M4_POST_PAIR_DATASET_SCHEMA_VERSION: &str =
    "ten-minute-m4-post-pair-dataset.v1";

pub struct M4PostPairDatasetRow {
    pub event_cluster_id: String,
    pub activated_at_ms: i64,
    pub target_settlement_ms: i64,
    pub strike_price: f64,
    pub settlement_price: f64,
    pub m2_z_up_probability: f64,
    pub m2_momentum_up_probability: f64,
    pub m3_up_probability: f64,
    pub actual_up: bool,
    pub actionable: bool,
}
```

Read the append-only `m2_future_oos_events_v2.csv`, group by event id, and retain only events containing all three frozen candidate predictions. Use the M3 observation timestamp as `T*`. Join the nearest pricing sample to `T*` and `T*+600_000`, requiring each absolute timestamp gap to be at most 5,000 ms. Exclude flat prices. Sort chronologically and hash the complete dataset identity.

Do not use the recovery ledger to recompute phase probabilities.

**Step 4: Run the test and verify GREEN**

Run:

```bash
cargo test --test ten_minute_m4_post_pair_dataset
```

Expected: PASS.

**Step 5: Commit**

```bash
git add src/research/ten_minute_m4/post_pair_dataset.rs \
  src/research/ten_minute_m4/mod.rs \
  tests/ten_minute_m4_post_pair_dataset.rs
git commit -m "feat: build M4 post-pair dataset"
```

### Task 2: Fit bounded post-pair probability candidates

**Files:**
- Create: `src/research/ten_minute_m4/post_pair_model.rs`
- Modify: `src/research/ten_minute_m4/mod.rs`
- Test: `tests/ten_minute_m4_post_pair_model.rs`

**Step 1: Write failing model tests**

Test all candidate feature definitions and causal model validation:

```rust
#[test]
fn joint_candidate_uses_finite_clipped_phase_logits() {
    let features = post_pair_features(
        M4PostPairModelSpec::M2ZAndM3,
        0.0,
        1.0,
        0.75,
    );
    assert!(features.iter().all(|value| value.is_finite()));
}

#[test]
fn prediction_after_training_cutoff_is_research_only() {
    let prediction = predict_fixture_model();
    assert!((0.0..=1.0).contains(&prediction.up_probability));
    assert!(!prediction.actionable);
}

#[test]
fn prediction_at_or_before_training_cutoff_is_rejected() {
    // Assert a stable strictly-causal validation error.
}
```

**Step 2: Run the test and verify RED**

Run:

```bash
cargo test --test ten_minute_m4_post_pair_model
```

Expected: FAIL because the post-pair model API does not exist.

**Step 3: Implement the candidate family**

Implement these model specs:

```rust
pub enum M4PostPairModelSpec {
    M2ZOnly,
    M2MomentumOnly,
    M3Only,
    M2ZAndM3,
    M2MomentumAndM3,
    JointWithDisagreement,
}
```

Clip source probabilities to `[1e-6, 1-1e-6]` before converting to logits. Keep the interaction feature bounded. Fit a regularized logistic model with stored means, scales, coefficients, training cutoff, source dataset hash, and artifact hash. Reject non-finite inputs, unsupported schemas, actionable artifacts, invalid hashes, and predictions whose activation time is not strictly after the training cutoff.

**Step 4: Run the test and verify GREEN**

Run:

```bash
cargo test --test ten_minute_m4_post_pair_model
```

Expected: PASS.

**Step 5: Commit**

```bash
git add src/research/ten_minute_m4/post_pair_model.rs \
  src/research/ten_minute_m4/mod.rs \
  tests/ten_minute_m4_post_pair_model.rs
git commit -m "feat: fit M4 post-pair candidates"
```

### Task 3: Select the model chronologically and seal the holdout

**Files:**
- Create: `src/research/ten_minute_m4/post_pair_training.rs`
- Modify: `src/research/ten_minute_m4/mod.rs`
- Test: `tests/ten_minute_m4_post_pair_training.rs`

**Step 1: Write failing training tests**

Test that:

- the final 100 event ids are absent from every development fit and fold;
- folds expand chronologically and never train through their validation start;
- candidates are selected by development OOF Log Loss, then Brier;
- a joint model cannot pass if it fails to beat fixed `0.5`, M2-only, or M3-only on the same holdout;
- ECE or high-confidence-error regression creates a stable blocker;
- persistence refuses overwrite and never writes an actionable model.

Use an assertion shaped like:

```rust
assert!(report
    .development_folds
    .iter()
    .all(|fold| fold.train_through_ms < fold.validation_start_ms));
assert!(report.holdout_event_ids.iter().all(|id| !development_ids.contains(id)));
```

**Step 2: Run the test and verify RED**

Run:

```bash
cargo test --test ten_minute_m4_post_pair_training
```

Expected: FAIL because chronological post-pair training does not exist.

**Step 3: Implement training and artifacts**

Create a configuration with `holdout_events=100`, a small L2 grid, minimum fold sizes, ECE threshold, and high-confidence threshold. Persist versioned files for:

```text
m4_post_pair_dataset_v1.json
m4_post_pair_research_model_v1.json
m4_post_pair_training_report_v1.json
m4_post_pair_candidate_v1.json  # only when every gate passes
```

Always persist the best research model for shadow evidence with `actionable=false`. Candidate creation remains separately governed and may remain absent.

**Step 4: Run the test and verify GREEN**

Run:

```bash
cargo test --test ten_minute_m4_post_pair_training
```

Expected: PASS.

**Step 5: Commit**

```bash
git add src/research/ten_minute_m4/post_pair_training.rs \
  src/research/ten_minute_m4/mod.rs \
  tests/ten_minute_m4_post_pair_training.rs
git commit -m "feat: validate M4 post-pair training"
```

### Task 4: Add training and read-only status CLI commands

**Files:**
- Modify: `src/main/cli.rs`
- Modify: `src/main/dispatch.rs`
- Modify: `src/main/tests.rs`
- Modify: `src/main.rs`
- Test: `tests/ten_minute_m4_cli.rs`

**Step 1: Write failing CLI tests**

Require:

```text
ten-minute-m4 train-post-pair
ten-minute-m4 post-pair-status
```

Assert required arguments include the frozen future-OOS event table, pricing samples, output directory, and holdout size. Status must be read-only. CLI output must include sample counts, time range, selected spec, all baseline and holdout diagnostics, blockers, and `RESEARCH ONLY · NO TRADE · actionable=false`.

**Step 2: Run the tests and verify RED**

Run:

```bash
cargo test --test ten_minute_m4_cli post_pair
cargo test --lib main::tests::parses_ten_minute_m4_post_pair_commands
```

Expected: FAIL because the subcommands are missing.

**Step 3: Implement thin dispatch adapters**

Keep dataset and training behavior inside `research::ten_minute_m4`. Dispatch only validates paths, invokes the public workflow, and prints the report. Do not start a loop from Rust.

**Step 4: Run the tests and verify GREEN**

Run the same two commands. Expected: PASS.

**Step 5: Commit**

```bash
git add src/main/cli.rs src/main/dispatch.rs src/main/tests.rs src/main.rs \
  tests/ten_minute_m4_cli.rs
git commit -m "feat: expose M4 post-pair training CLI"
```

### Task 5: Build the independent post-pair shadow state engine

**Files:**
- Create: `src/research/ten_minute_m4/post_pair_shadow.rs`
- Modify: `src/research/ten_minute_m4/mod.rs`
- Test: `tests/ten_minute_m4_post_pair_shadow.rs`

**Step 1: Write failing lifecycle tests**

Cover:

```rust
#[test]
fn shadow_activates_only_after_both_phase_predictions() {
    // M2 exists at +120s but activation remains None.
    // M3 exists at +180s and creates exactly one activation.
}

#[test]
fn activation_uses_m3_snapshot_as_new_strike_and_adds_600_seconds() {
    assert_eq!(event.strike_price, m3_snapshot.price);
    assert_eq!(event.target_settlement_ms, m3_snapshot.sample_time_ms + 600_000);
}

#[test]
fn missing_momentum_fails_closed_when_the_selected_spec_requires_it() {
    // The source M2-momentum model has no missingness feature.
}

#[test]
fn late_settlement_is_not_evaluable() {
    // No snapshot in [target, target+5s] must not fabricate a result.
}
```

Also test stale/low-quality phase snapshots, invalid source model hashes, model cutoff violations, restart recovery, bounded in-memory state, and append-once terminal records.

**Step 2: Run the test and verify RED**

Run:

```bash
cargo test --test ten_minute_m4_post_pair_shadow
```

Expected: FAIL because the independent state engine does not exist.

**Step 3: Implement the minimal state engine**

Reuse shared CSV parsing and feature derivation where possible, but own these M4 artifacts:

```text
m4_post_pair_shadow_identity_v1.json
m4_post_pair_shadow_state_v1.json
m4_post_pair_shadow_events_v1.csv
m4_post_pair_shadow_report_v1.json
m4_post_pair_shadow_state_v1.lock
```

Initialization freezes copies and hashes of the selected post-pair research model and the three phase models. The update path reads raw pricing samples and microstructure snapshots directly; it must not load `m2_live_shadow_state_v1.json`.

At `T0+120s`, compute M2-Z and compute M2-momentum only when causal momentum exists. At `T0+180s`, compute M3 and activate only when every source probability required by the selected post-pair specification exists. A selected momentum specification fails closed when momentum is absent; it never substitutes zero. Freeze the M3 snapshot price and target `snapshot_time+600_000`. Reconcile settlement from the first `AggTradeLast` microstructure sample in `[target, target+5_000]`. Persist state atomically and append terminal CSV rows once.

**Step 4: Run the test and verify GREEN**

Run:

```bash
cargo test --test ten_minute_m4_post_pair_shadow
```

Expected: PASS.

**Step 5: Commit**

```bash
git add src/research/ten_minute_m4/post_pair_shadow.rs \
  src/research/ten_minute_m4/mod.rs \
  tests/ten_minute_m4_post_pair_shadow.rs
git commit -m "feat: run independent M4 post-pair shadow"
```

### Task 6: Expose shadow init, update, and status commands

**Files:**
- Modify: `src/main/cli.rs`
- Modify: `src/main/dispatch.rs`
- Modify: `src/main/tests.rs`
- Modify: `src/main.rs`
- Test: `tests/ten_minute_m4_cli.rs`

**Step 1: Write failing command tests**

Require:

```text
ten-minute-m4 shadow init
ten-minute-m4 shadow update
ten-minute-m4 shadow status
```

`init` takes the post-pair research model, phase-model directory, pricing samples, microstructure stream, and output directory. `update` and `status` take only the initialized output directory. Assert status is read-only and incompatible initialization refuses overwrite.

**Step 2: Run the tests and verify RED**

Run:

```bash
cargo test --test ten_minute_m4_cli shadow
cargo test --lib main::tests::parses_ten_minute_m4_shadow_commands
```

Expected: FAIL because the shadow command group is missing.

**Step 3: Implement thin CLI adapters and concise display**

Before activation, print M2 frozen/M3 pending. After activation, print the three phase probabilities, selected fusion probability, disagreement, strike timestamp and price, remaining seconds, freshness, blocker, and research-only status. Display code must not change state.

**Step 4: Run the tests and verify GREEN**

Run the same commands. Expected: PASS.

**Step 5: Commit**

```bash
git add src/main/cli.rs src/main/dispatch.rs src/main/tests.rs src/main.rs \
  tests/ten_minute_m4_cli.rs
git commit -m "feat: expose M4 post-pair shadow CLI"
```

### Task 7: Add the one-command single-instance launcher

**Files:**
- Create: `scripts/start_ten_minute_m4_shadow.sh`
- Create: `scripts/tests/test_ten_minute_m4_shadow_launcher.sh`
- Modify: `tests/start_services_script.rs`

**Step 1: Write the failing launcher tests**

Test help text, argument forwarding, automatic initialization, update/status loop order, `--once`, graceful signal cleanup, stale-lock recovery, and a second live owner exiting with status 78 without killing the first owner.

**Step 2: Run the tests and verify RED**

Run:

```bash
bash scripts/tests/test_ten_minute_m4_shadow_launcher.sh
cargo test --test start_services_script m4_shadow
```

Expected: FAIL because the launcher is missing.

**Step 3: Implement the launcher**

Default to:

```text
binary=target/release/trading_system
output-dir=logs/ten_minute_m4_post_pair_oos_v1
samples=logs/ten_minute_pricing_samples_v4.csv
microstructure=logs/microstructure_state_samples_v4.csv
interval-sec=5
```

Use `scripts/lib/single_instance.sh` with a lifetime lock under the output directory. Validate every frozen artifact before acquiring the loop lock. Retry transient update failures with concise messages; treat ownership/configuration status 78 as permanent for that invocation.

**Step 4: Run the tests and verify GREEN**

Run the same commands. Expected: PASS.

**Step 5: Commit**

```bash
git add scripts/start_ten_minute_m4_shadow.sh \
  scripts/tests/test_ten_minute_m4_shadow_launcher.sh \
  tests/start_services_script.rs
git commit -m "feat: launch M4 post-pair shadow"
```

### Task 8: Train on current real data and audit the result

**Files:**
- Create: `docs/research/2026-08-17-m4-post-pair-training-results.md`
- Output: `artifacts/research_runs/ten_minute_m4_post_pair_v1_20260817/`

**Step 1: Build a release binary**

Run:

```bash
cargo build --release
```

Expected: PASS.

**Step 2: Run the isolated training command**

Use the current append-only future-OOS event table and pricing samples. Set `holdout-events=100`. Write only to a new empty research-run directory.

**Step 3: Inspect the persisted identities and metrics**

Verify the dataset contains exactly the causally admissible joined events, the sealed holdout ids are the latest 100 events, all model training cutoffs precede holdout activation, and all artifacts are non-actionable.

Report, for every candidate and baseline:

- development and holdout event counts;
- Brier, Log Loss, AUC, ECE;
- high-confidence sample count and wrong rate;
- calibration intercept and slope;
- session and volatility coverage;
- blockers and whether a candidate was created.

Do not describe the model as improved unless the sealed holdout supports that claim.

**Step 4: Write the reproducible research note**

Document exact source hashes, command, metrics, limitations, and the fact that the new horizon differs from the old M4 target.

**Step 5: Commit**

```bash
git add docs/research/2026-08-17-m4-post-pair-training-results.md
git commit -m "docs: record M4 post-pair training result"
```

### Task 9: Initialize one clean shadow run and verify restart safety

**Files:**
- Output: `logs/ten_minute_m4_post_pair_oos_v1/`

**Step 1: Run one-shot initialization and update**

Run the launcher with `--once` against the frozen research model, frozen phase models, and live raw streams.

**Step 2: Verify artifacts and console semantics**

Confirm identity, state, report, and lock behavior. Confirm output says `RESEARCH ONLY`, `NO TRADE`, and `actionable=false`.

**Step 3: Repeat the one-shot update**

Verify no prediction or terminal event is duplicated.

**Step 4: Start and stop the continuous launcher once**

Verify exactly one owner, advancing timestamps, concise output, and clean signal shutdown. Do not add it to the full-strategy supervisor in this task.

### Task 10: Run complete regression and finalize the branch

**Files:**
- Modify only files required by failures caused by this feature.

**Step 1: Run formatting**

```bash
cargo fmt --check
```

Expected: PASS.

**Step 2: Run focused regressions**

```bash
cargo test --test ten_minute_m4_post_pair_dataset \
  --test ten_minute_m4_post_pair_model \
  --test ten_minute_m4_post_pair_training \
  --test ten_minute_m4_post_pair_shadow \
  --test ten_minute_m4_cli \
  --test start_services_script
bash scripts/tests/test_ten_minute_m4_shadow_launcher.sh
```

Expected: PASS.

**Step 3: Run the complete suite**

```bash
cargo test --all-targets
```

Expected: PASS. If sandbox listener permissions fail, rerun the same suite outside the sandbox and retain the exit evidence.

**Step 4: Verify repository state**

Check `git status --short`, inspect the final commits, and confirm existing M2/M3 and original M4 artifacts were not overwritten.

**Step 5: Report strategy impact**

State explicitly that only research training, research state orchestration, CLI display, and shadow collection changed. Live and paper strategy behavior remains unchanged.
