# Ten-Minute M2 Internal Probability Implementation Plan

> **For Claude:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task.

**Goal:** Build a research-only M2 BTC ten-minute terminal probability dataset, frozen logistic candidates, validation report, and independent CLI without changing Alpha, Paper, Live, Crowd Entry, or existing pricing behavior.

**Architecture:** Add a self-contained `research::ten_minute_m2` module. It strictly joins existing ten-minute settled events to causal microstructure snapshots at M2/M3, trains only the three predeclared candidates, evaluates them chronologically, and persists versioned non-actionable artifacts. The main binary exposes dataset/train/validate/status commands; no runtime strategy module imports the new model.

**Tech Stack:** Rust, Clap, Serde JSON, existing durable atomic JSON storage, existing CSV parsing conventions, Cargo test.

---

### Task 1: Define the causal M2 dataset contract

**Files:**
- Create: `src/research/ten_minute_m2/mod.rs`
- Create: `src/research/ten_minute_m2/dataset.rs`
- Modify: `src/research/mod.rs`
- Test: `tests/ten_minute_m2_dataset.rs`

**Step 1: Write the failing tests**

Add focused tests that construct tiny local pricing-markout and microstructure
CSV fixtures and assert:

- one settled ten-minute event produces at most one M2 row and one M3 row;
- M2 uses the nearest sample at or before the exact M2 timestamp and rejects a
  future-only sample;
- an observation older than the configured age tolerance is rejected;
- `z_remaining` equals distance divided by the M0 volatility scaled by the
  square root of remaining time;
- zero, missing, or non-finite M0 volatility is rejected rather than imputed;
- flat, late, duplicate, and ambiguous settlements remain counted in the
  manifest but are not scored rows;
- the output contains no Polymarket probability field.

**Step 2: Run the test to verify RED**

Run: `cargo test --test ten_minute_m2_dataset -- --nocapture`

Expected: compilation fails because `research::ten_minute_m2` and its dataset
API do not exist.

**Step 3: Implement the minimal dataset module**

Define versioned serializable structures for:

- input provenance and SHA-256 hashes;
- accepted M2/M3 event rows;
- rejection counts by explicit reason;
- dataset cutoff and discovery/OOS cohort identity.

Load the existing v4 ten-minute markout CSV and v4 microstructure-state CSV,
deduplicate by event cluster, perform only as-of joins, and compute the frozen
features from the design. Use an indexed time vector and binary search rather
than scanning the whole microstructure file per event.

**Step 4: Run the focused test to verify GREEN**

Run: `cargo test --test ten_minute_m2_dataset -- --nocapture`

Expected: all dataset contract tests pass.

**Step 5: Commit**

```bash
git add src/research/mod.rs src/research/ten_minute_m2/mod.rs src/research/ten_minute_m2/dataset.rs tests/ten_minute_m2_dataset.rs
git commit -m "feat: build causal ten-minute M2 dataset"
```

### Task 2: Add the frozen probability artifact and inference contract

**Files:**
- Create: `src/research/ten_minute_m2/model.rs`
- Modify: `src/research/ten_minute_m2/mod.rs`
- Test: `tests/ten_minute_m2_model.rs`

**Step 1: Write the failing tests**

Test that:

- `m2_z_only.v1` accepts exactly `z_remaining`;
- `m2_z_momentum.v1` accepts exactly `z_remaining` and
  `price_change_60s_bps` in a frozen order;
- `m3_distance_shadow.v1` accepts exactly `distance_to_strike_bps`;
- scaling is learned from the supplied training rows only;
- inference rejects a schema mismatch, feature mismatch, non-finite input, and
  a timestamp at or before the training cutoff;
- all candidates serialize with `actionable=false`;
- identical inputs produce byte-identical model identity and probabilities.

**Step 2: Run the test to verify RED**

Run: `cargo test --test ten_minute_m2_model -- --nocapture`

Expected: compilation fails because the frozen M2 model types do not exist.

**Step 3: Implement minimal frozen L2 logistic inference**

Add a dedicated schema such as `ten-minute-m2-probability-model.v1` containing
candidate name, protocol hash, training cutoff, ordered feature names, means,
scales, coefficients, L2 value, training summary, validation state, blockers,
and `actionable: false`. Keep the inference API in `research`; do not export it
through `alpha`.

**Step 4: Run the focused test to verify GREEN**

Run: `cargo test --test ten_minute_m2_model -- --nocapture`

Expected: all model contract tests pass.

**Step 5: Commit**

```bash
git add src/research/ten_minute_m2/model.rs src/research/ten_minute_m2/mod.rs tests/ten_minute_m2_model.rs
git commit -m "feat: define frozen M2 probability candidates"
```

### Task 3: Implement chronological training and evaluation

**Files:**
- Create: `src/research/ten_minute_m2/training.rs`
- Create: `src/research/ten_minute_m2/metrics.rs`
- Modify: `src/research/ten_minute_m2/mod.rs`
- Test: `tests/ten_minute_m2_training.rs`

**Step 1: Write the failing tests**

Test that:

- whole event clusters never cross train/selection/holdout boundaries;
- every validation timestamp is strictly later than its fold training cutoff;
- the embargo removes boundary-adjacent events;
- L2 selection reads only prior selection outcomes;
- expanding walk-forward predictions are deterministic;
- Brier, Log Loss, AUC, ECE, calibration intercept/slope, and high-confidence
  error rate match small hand-calculated examples;
- block-bootstrap resamples chronological event blocks and returns a stable
  seeded interval;
- a candidate cannot pass when the Brier interval crosses zero, Log Loss loses,
  calibration fails, sample count is below 1,000, or regime coverage is absent;
- historical discovery training is always `collecting_oos` or
  `research_rejected`, never accepted.

**Step 2: Run the test to verify RED**

Run: `cargo test --test ten_minute_m2_training -- --nocapture`

Expected: compilation fails because training and metric APIs do not exist.

**Step 3: Implement the minimal trainer**

Implement deterministic Newton/IRLS logistic fitting with an intercept and L2
penalty on non-intercept coefficients. Select L2 from a small frozen grid using
time-ordered selection data. Produce a final chronological holdout and expanding
walk-forward report for all three candidates. Do not add calibration fitting in
v1; report calibration quality directly so a small sample cannot manufacture
confidence through another fitted layer.

**Step 4: Run the focused test to verify GREEN**

Run: `cargo test --test ten_minute_m2_training -- --nocapture`

Expected: all training and gate tests pass.

**Step 5: Commit**

```bash
git add src/research/ten_minute_m2/training.rs src/research/ten_minute_m2/metrics.rs src/research/ten_minute_m2/mod.rs tests/ten_minute_m2_training.rs
git commit -m "feat: train and validate M2 probability candidates"
```

### Task 4: Persist versioned artifacts atomically

**Files:**
- Create: `src/research/ten_minute_m2/artifact.rs`
- Modify: `src/research/ten_minute_m2/mod.rs`
- Test: `tests/ten_minute_m2_artifact.rs`

**Step 1: Write the failing tests**

Test that dataset, report, and candidate model JSON files round-trip, reject an
unsupported protocol, and use durable atomic replacement. Test that a failed
write leaves no partial final artifact and that training cannot overwrite an
artifact marked accepted.

**Step 2: Run the test to verify RED**

Run: `cargo test --test ten_minute_m2_artifact -- --nocapture`

Expected: compilation fails because persistence APIs do not exist.

**Step 3: Implement persistence**

Reuse `storage::atomic_json::write_pretty_durable`. Store dataset manifest,
dataset rows, training report, and candidate models under a caller-supplied
versioned output directory. Validate the protocol and candidate identity on
load.

**Step 4: Run the focused test to verify GREEN**

Run: `cargo test --test ten_minute_m2_artifact -- --nocapture`

Expected: all artifact tests pass.

**Step 5: Commit**

```bash
git add src/research/ten_minute_m2/artifact.rs src/research/ten_minute_m2/mod.rs tests/ten_minute_m2_artifact.rs
git commit -m "feat: persist M2 research artifacts atomically"
```

### Task 5: Add the independent research CLI

**Files:**
- Modify: `src/main/cli.rs`
- Modify: `src/main/dispatch.rs`
- Modify: `src/main.rs`
- Test: `src/main/tests.rs`
- Test: `tests/ten_minute_m2_cli.rs`

**Step 1: Write the failing tests**

Add parser and process-level tests for:

```text
trading_system ten-minute-m2 dataset
trading_system ten-minute-m2 train
trading_system ten-minute-m2 validate
trading_system ten-minute-m2 status
```

Assert that output labels historical results as discovery, prints candidate and
OOS sample counts separately, lists gate blockers, prints `不可执行`, rejects
identical input/output paths, and never mutates the input logs.

**Step 2: Run the tests to verify RED**

Run: `cargo test ten_minute_m2 -- --nocapture`

Expected: parser and process tests fail because the command is absent.

**Step 3: Implement CLI dispatch**

Add one nested Clap command with explicit pricing markout, microstructure state,
dataset, artifact, report, output-directory, age-tolerance, and seed arguments.
Keep defaults repository-relative but display resolved paths. Make `status`
read-only.

**Step 4: Run the focused tests to verify GREEN**

Run: `cargo test ten_minute_m2 -- --nocapture`

Expected: all M2 CLI and module tests pass.

**Step 5: Commit**

```bash
git add src/main.rs src/main/cli.rs src/main/dispatch.rs src/main/tests.rs tests/ten_minute_m2_cli.rs
git commit -m "feat: add ten-minute M2 research CLI"
```

### Task 6: Run the current real-data discovery replay

**Files:**
- Create at runtime: `artifacts/research_runs/ten_minute_m2_initial_20260813/*`

**Step 1: Build a frozen dataset**

Run the new dataset command against:

- `/Users/dongqing/trading_system/logs/ten_minute_pricing_markouts_v4.csv`
- `/Users/dongqing/trading_system/logs/microstructure_state_samples_v4.csv`

Write only into a new versioned research output directory.

Expected: manifest reports accepted M2/M3 events, exact source hashes, source
time coverage, and rejection counts.

**Step 2: Train all three frozen candidates**

Run the train command on the frozen dataset.

Expected: three non-actionable candidates and one chronological comparison
report are written atomically; no accepted model is overwritten.

**Step 3: Inspect status and validation wording**

Run the status and validate commands.

Expected: historical metrics are labelled `discovery_replay`; future OOS count
is zero; release state is `collecting_oos` or `research_rejected`; blockers are
explicit.

**Step 4: Record the exact command and results**

Add a short runbook section to the design document containing copyable commands
and the generated artifact paths. Do not promote the candidate.

**Step 5: Commit documentation only**

```bash
git add docs/plans/2026-08-13-ten-minute-m2-internal-probability-design.md
git commit -m "docs: record initial M2 discovery replay"
```

### Task 7: Full verification

**Files:**
- Modify only if required by formatting or test fixes: files introduced above

**Step 1: Check formatting**

Run: `cargo fmt --check`

Expected: exit 0.

**Step 2: Run focused M2 tests**

Run: `cargo test ten_minute_m2 -- --nocapture`

Expected: all M2 tests pass with zero failures.

**Step 3: Run the complete regression suite**

Run: `cargo test`

Expected: exit 0 with zero failures; explicitly report ignored research tests.

**Step 4: Verify isolation**

Run: `git diff main...HEAD -- src/alpha src/app config.yaml`

Expected: no strategy, Paper, Live, or configuration behavior change. Main CLI
files may change, but `src/app` and `src/alpha` must remain untouched.

**Step 5: Inspect final changes**

Run: `git status --short` and `git log --oneline main..HEAD`.

Expected: only planned source, tests, and documentation are tracked; generated
research artifacts remain untracked/ignored.

