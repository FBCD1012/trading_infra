# Rolling Joint + Kline Fusion Implementation Plan

> **For Claude:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task.

**Goal:** Train and audit a three-month BTCUSDT model that combines causal M2/M3 + Path joint evidence with complete multi-scale Binance 1m Kline state for an actual-entry-plus-ten-minute target.

**Architecture:** Add a research-only dataset builder that joins the existing verified raw joint windows with checksum-verified official Klines and re-labels each row from verified aggregate executions. Evaluate joint-only, Kline-only, and joint-plus-Kline tree models on identical chronological folds with a ten-minute embargo, then fit separate all-history research candidates and atomically publish a non-actionable artifact.

**Tech Stack:** Rust 2024, `trading-core`, `trading-infra` verified archive readers, `trading-research` shallow tree ensemble, Serde JSON/JSONL, Node.js SHA-256 auditor.

---

### Task 1: Complete Binance 1m Kline contract

**Files:**
- Modify: `crates/trading-infra/src/historical_data.rs`
- Test: `crates/trading-infra/tests/historical_kline.rs`

**Step 1: Write the failing tests**

Test parsing all 12 USD-M fields, rejecting malformed timestamps/non-finite OHLCV/invalid taker
volume, and retaining official archive identity.

**Step 2: Verify RED**

Run: `cargo test --offline -p trading-infra --test historical_kline -j1`

Expected: FAIL because the typed Kline visitor does not exist.

**Step 3: Implement the typed visitor**

Add a validated `HistoricalKline1m` shape and `visit_kline_1m`. Reuse `visit_verified_csv`; do not
create a second decompressor or checksum implementation.

**Step 4: Verify GREEN**

Run the same test and require all tests to pass.

**Step 5: Commit**

Commit only the Kline reader and its focused test.

### Task 2: Build causal joint-plus-Kline rows

**Files:**
- Create: `crates/trading-research/src/rolling_joint_kline.rs`
- Create: `crates/trading-research/src/rolling_joint_kline/dataset.rs`
- Modify: `crates/trading-research/src/lib.rs`
- Test: `crates/trading-research/tests/rolling_joint_kline_dataset.rs`

**Step 1: Write failing causality and identity tests**

Cover complete six-candle and 5/10/20/30/60-minute history, exact feature order, rejection of a
missing minute, no change when post-cutoff candles/trades change, actual entry plus 600-second target,
and exclusion of realized future Path labels from inference.

**Step 2: Verify RED**

Run: `cargo test --offline -p trading-research --test rolling_joint_kline_dataset -j1`

Expected: FAIL because the module and row builder do not exist.

**Step 3: Implement minimal dataset builder**

Join raw window identity, causal M2/M3/Path evidence, complete Kline features, and the rolling target.
Store source tier, archive identities, cutoff, entry and target trade identities, MFE/MAE, and explicit
rejection reasons.

**Step 4: Verify GREEN**

Run the focused test and require all tests to pass.

**Step 5: Commit**

Commit only the dataset contract, builder, library export, and test.

### Task 3: Train three paired model variants

**Files:**
- Create: `crates/trading-research/src/rolling_joint_kline/training.rs`
- Test: `crates/trading-research/tests/rolling_joint_kline_training.rs`

**Step 1: Write failing model tests**

Prove joint-only, Kline-only, and combined models use exact named feature blocks; fit deterministically;
reject identity/cutoff/width mismatches; and never expose labels in prediction inputs.

**Step 2: Verify RED**

Run: `cargo test --offline -p trading-research --test rolling_joint_kline_training -j1`

Expected: FAIL because the three-model trainer does not exist.

**Step 3: Implement minimal trainers**

Reuse the existing shallow tree ensemble and deterministic fitting. Do not add an algorithm sweep in
this task. Persist feature names and source identity in each model.

**Step 4: Verify GREEN**

Run the focused test and require all tests to pass.

**Step 5: Commit**

Commit only training code and tests.

### Task 4: Walk-forward comparison and all-history refit

**Files:**
- Create: `crates/trading-research/src/rolling_joint_kline/backtest.rs`
- Test: `crates/trading-research/tests/rolling_joint_kline_backtest.rs`

**Step 1: Write failing split tests**

Require the existing seven chronological test weeks, training target end at least 600 seconds before
test start, identical accepted test IDs for all models, fold-local fitting, and a final-fit cutoff equal
to the maximum eligible historical target rather than any test metric selection.

**Step 2: Verify RED**

Run: `cargo test --offline -p trading-research --test rolling_joint_kline_backtest -j1`

Expected: FAIL because the comparison runner does not exist.

**Step 3: Implement evaluation and final refit**

Produce fold/daily/aggregate Log Loss, Brier, AUC, ECE, accuracy, probability bands, high-confidence
errors, path metrics, and paired deltas. After freezing evaluation, fit all three final research models
on every eligible row without reporting their training score as OOS.

**Step 4: Verify GREEN**

Run the focused test and require all tests to pass.

**Step 5: Commit**

Commit only backtest/final-refit code and tests.

### Task 5: Immutable artifact, operator runner, and audit

**Files:**
- Create: `crates/trading-research/src/rolling_joint_kline/artifact.rs`
- Create: `crates/trading-research/src/bin/rolling_joint_kline_research.rs`
- Create: `crates/trading-research/tests/rolling_joint_kline_artifact.rs`
- Create: `scripts/run_rolling_joint_kline_research.sh`
- Create: `scripts/audit_rolling_joint_kline_artifact.mjs`

**Step 1: Write failing artifact tests**

Require atomic no-overwrite publication, exact file hashes, source hashes, `future_oos=false`,
`actionable=false`, separate walk-forward and final-fit sections, and tamper rejection.

**Step 2: Verify RED**

Run: `cargo test --offline -p trading-research --test rolling_joint_kline_artifact -j1`

Expected: FAIL because the artifact publisher does not exist.

**Step 3: Implement runner and auditor**

The runner reuses local verified archives, permits explicit official-archive download only when
requested, never touches live collectors, and publishes a new immutable directory. The shell launcher
uses no GNU-only `awk` behavior. The Node auditor independently rehashes every payload.

**Step 4: Verify GREEN**

Run the focused test, `bash -n`, and the Node auditor against a synthetic fixture.

**Step 5: Commit**

Commit only artifact, binary, launcher, auditor, and tests.

### Task 6: Execute full three-month research and report

**Files:**
- Create: `artifacts/research/rolling_joint_kline_20261012_v1/` through the runner only

**Step 1: Run all focused tests**

Run all new Kline/fusion tests plus existing rolling-entry and historical-joint regression tests.

**Step 2: Compile the research binary**

Run: `cargo check --offline -p trading-research --bin rolling_joint_kline_research -j1`

**Step 3: Execute the historical workflow**

Run: `TRADING_RUNTIME_ROOT="$PWD" bash scripts/run_rolling_joint_kline_research.sh`

Expected: checksum-verified source intake, 7 fold summaries, final refit, immutable artifact, and
independent audit success. No runtime or live model changes.

**Step 4: Inspect evidence**

Compare the three variants on identical rows, inspect every fold and probability band, list rejection
counts, and explicitly state whether Kline adds stable value beyond the joint block.

**Step 5: Final verification**

Run focused tests again, `cargo check`, `bash -n`, artifact audit, and `git diff --check`; report exact
commands, sample counts, metrics, limitations, and artifact paths.
