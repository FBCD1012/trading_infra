# Ten-Minute Joint Probability V1 Implementation Plan

> **For Codex:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task.

**Goal:** Train and shadow-run a research-only terminal UP/DOWN probability model that combines M2, M3 and Path Risk V2 predictions from causally aligned ten-minute windows.

**Architecture:** Build a pure research dataset adapter over the existing Binance Vision Path V2 replay. It produces frozen M2/M3 base probabilities and causal Path V2 prediction features for each phase, then fits a regularized binary logistic meta-model in chronological folds. A standalone research binary reads only complete joint-shadow events and emits the frozen model probability without touching runtime strategy paths.

**Tech Stack:** Rust workspace; `trading-core` logistic training/metrics; `trading-research` artifacts, replay adapters and CLI; JSON artifacts; CSV ledgers.

---

### Task 1: Define the joint-probability contracts

**Files:**
- Create: `crates/trading-research/src/ten_minute_joint_probability/contracts.rs`
- Create: `crates/trading-research/src/ten_minute_joint_probability/mod.rs`
- Test: `tests/ten_minute_joint_probability_contract.rs`

**Step 1: Write the failing test**

Define a frozen artifact and row with exact identity, source tier, cutoff, feature order, coefficients, normalization, and `actionable=false`. Test that missing fields, future cutoff, unknown source tier, malformed probability, invalid path quantiles, and `actionable=true` are rejected.

**Step 2: Run test to verify it fails**

Run: `cargo test --test ten_minute_joint_probability_contract`

Expected: FAIL because the module/contracts do not exist.

**Step 3: Write minimal implementation**

Implement `JointProbabilityRowV1`, `JointProbabilityArtifactV1`, source-tier enum, validation, and the explicit eight-feature order:

`intercept, logit_m2, logit_m3, m2_p80_asymmetry, m3_p80_asymmetry, log_scale_m2, log_scale_m3, regime_indicators`.

**Step 4: Run test to verify it passes**

Run: `cargo test --test ten_minute_joint_probability_contract`

**Step 5: Commit**

```bash
git add crates/trading-research/src/ten_minute_joint_probability tests/ten_minute_joint_probability_contract.rs
git commit -m "feat: define joint probability contracts"
```

### Task 2: Build causally aligned reconstructed rows

**Files:**
- Create: `crates/trading-research/src/ten_minute_joint_probability/dataset.rs`
- Modify: `crates/trading-research/src/ten_minute_joint_probability/mod.rs`
- Test: `tests/ten_minute_joint_probability_dataset.rs`

**Step 1: Write the failing test**

Use a small Path V2 replay fixture. Require one row per phase only when M2/M3 model predictions and Path V2 predicted quantiles are each computed at-or-before their observation time. Require actual direction only as label. Reject future-path quantities used as features, mismatched window identity, missing phase, and duplicate window.

**Step 2: Run test to verify it fails**

Run: `cargo test --test ten_minute_joint_probability_dataset`

**Step 3: Write minimal implementation**

Load `path_v2_dataset_v1.json(.gz)`, build M2/M3 dataset rows, train only fold-local base M2/M3 and Path V2 predictors on strictly earlier windows, then derive only their predicted P80 asymmetry/scale/regime inputs. Emit immutable `joint_probability_dataset.v1` plus manifest containing every fold cutoff and source identity.

**Step 4: Run test to verify it passes**

Run: `cargo test --test ten_minute_joint_probability_dataset`

**Step 5: Commit**

```bash
git add crates/trading-research/src/ten_minute_joint_probability tests/ten_minute_joint_probability_dataset.rs
git commit -m "feat: build joint probability dataset"
```

### Task 3: Train with chronological leakage protection

**Files:**
- Create: `crates/trading-research/src/ten_minute_joint_probability/training.rs`
- Create: `crates/trading-research/src/ten_minute_joint_probability/report.rs`
- Test: `tests/ten_minute_joint_probability_training.rs`

**Step 1: Write the failing test**

Create chronological fixture windows and assert 60/20/20 split, six-window embargo, training cutoff before every validation/holdout prediction, deterministic coefficients, and that no holdout label is used for normalization or coefficient fitting.

**Step 2: Run test to verify it fails**

Run: `cargo test --test ten_minute_joint_probability_training`

**Step 3: Write minimal implementation**

Use `trading_core::logistic_training::fit_weighted_logistic`; standardize with training-only means/scales; fit L2 grid on the selection segment; evaluate the sealed holdout against walk-forward M2, M3 and simple average baselines on identical rows. The base M2/M3/Path models for each holdout row must be fitted before that row's window. Produce Brier, Log Loss, AUC, ECE, calibration, reliability bins and high-confidence errors.

**Step 4: Run test to verify it passes**

Run: `cargo test --test ten_minute_joint_probability_training`

**Step 5: Commit**

```bash
git add crates/trading-research/src/ten_minute_joint_probability tests/ten_minute_joint_probability_training.rs
git commit -m "feat: train leakage-safe joint probability"
```

### Task 4: Persist and expose the isolated training CLI

**Files:**
- Create: `crates/trading-research/src/ten_minute_joint_probability/persistence.rs`
- Create: `crates/trading-research/src/bin/ten_minute_joint_probability.rs`
- Test: `tests/ten_minute_joint_probability_cli.rs`

**Step 1: Write the failing test**

Test CLI rejects non-empty output directory, writes artifact/report/dataset manifest atomically, preserves reconstructed provenance, and never marks model actionable or Future OOS.

**Step 2: Run test to verify it fails**

Run: `cargo test --test ten_minute_joint_probability_cli`

**Step 3: Write minimal implementation**

Add `ten_minute_joint_probability train-reconstructed --dataset --m2-model-dir --path-candidate-dir --output-dir`. Output an isolated artifact directory and compact training report. Refuse publication if sealed holdout does not beat the selected baseline in both Brier and Log Loss; retain rejected report rather than deleting it.

**Step 4: Run test to verify it passes**

Run: `cargo test --test ten_minute_joint_probability_cli`

**Step 5: Commit**

```bash
git add crates/trading-research/src/ten_minute_joint_probability crates/trading-research/src/bin/ten_minute_joint_probability.rs tests/ten_minute_joint_probability_cli.rs
git commit -m "feat: add joint probability training cli"
```

### Task 5: Add live research-only joint inference

**Files:**
- Create: `crates/trading-research/src/ten_minute_joint_probability/live_shadow.rs`
- Create: `scripts/start_ten_minute_joint_probability_oos.sh`
- Test: `tests/ten_minute_joint_probability_live_shadow.rs`
- Test: `scripts/tests/test_start_ten_minute_joint_probability_oos.py`

**Step 1: Write the failing test**

Use a complete current joint-shadow event and prove inference renders `UP/DOWN`, provenance and `RESEARCH ONLY`. Assert incomplete, stale, mismatched or future-trained inputs produce no probability and no fallback heuristic.

**Step 2: Run test to verify it fails**

Run: `cargo test --test ten_minute_joint_probability_live_shadow`

**Step 3: Write minimal implementation**

Read only `JointShadowStateV1` complete events, validate artifact cutoff and model identities, append a dedicated OOS ledger, wait for settlement, and print probability plus later outcome comparison. The launcher owns only its own process and starts no Liquidity/M2/PathRisk producers.

**Step 4: Run test to verify it passes**

Run: `cargo test --test ten_minute_joint_probability_live_shadow && python3 -m unittest scripts.tests.test_start_ten_minute_joint_probability_oos`

**Step 5: Commit**

```bash
git add crates/trading-research/src/ten_minute_joint_probability scripts/start_ten_minute_joint_probability_oos.sh tests/ten_minute_joint_probability_live_shadow.rs scripts/tests/test_start_ten_minute_joint_probability_oos.py
git commit -m "feat: add joint probability future oos"
```

### Task 6: Train, verify, and preserve the candidate

**Files:**
- Create: `artifacts/research_runs/ten_minute_joint_probability_v1_<run-id>/...`
- Create: `docs/operations/ten-minute-joint-probability.md`

**Step 1: Run reconstruction training**

Run the new CLI against `ten_minute_binance_vision_path_v2_replay_20260524_20260821_v1/path_v2_dataset_v1.json.gz` and isolated output.

**Step 2: Verify the artifact**

Check source manifest, cutoff, split counts, baseline comparison and blockers. Do not overwrite M2/M3/Path artifacts or enable trading.

**Step 3: Run regression suite**

Run:

```bash
cargo fmt --check
cargo check --workspace --all-targets
cargo test --workspace --all-targets
bash -n scripts/start_ten_minute_joint_probability_oos.sh
```

**Step 4: Commit**

```bash
git add docs/operations/ten-minute-joint-probability.md
git commit -m "docs: operate joint probability research shadow"
```
