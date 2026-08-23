# Ten-Minute Reconstructed Pretraining Implementation Plan

> **For Claude:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task.

**Goal:** Train isolated historical-pretraining candidates for M2-Z, M2-Z+momentum and M3-distance from the audited 90-day Binance Vision replay.

**Architecture:** Add a strict reconstructed-replay adapter inside `trading-research`, convert validated paired replay events into existing `M2DatasetRow` values, and reuse the current chronological logistic trainer. Add one research-only CLI command that publishes a new immutable directory containing models, metrics and provenance without reading or changing Future OOS.

**Tech Stack:** Rust, serde/serde_json, clap, existing M2 training kernel, trading-infra atomic directory publishing, Cargo integration tests.

---

### Task 1: Lock the reconstructed input contract

**Files:**
- Create: `crates/trading-research/src/ten_minute_m2/reconstructed_pretrain.rs`
- Modify: `crates/trading-research/src/ten_minute_m2/mod.rs`
- Create: `tests/ten_minute_m2_reconstructed_pretrain.rs`

**Steps:**

1. Write failing tests for a valid paired event and rejection of wrong schema, non-reconstructed quality, missing M3, duplicate window and invalid numeric data.
2. Run `cargo test --test ten_minute_m2_reconstructed_pretrain reconstructed_loader -- --nocapture` and verify missing API failures.
3. Implement typed replay deserialization, SHA256 provenance and conversion to two `M2DatasetRow` values per event.
4. Run the focused loader tests and require PASS.
5. Commit the adapter independently.

### Task 2: Add large-cohort pretraining configuration and report

**Files:**
- Modify: `crates/trading-research/src/ten_minute_m2/reconstructed_pretrain.rs`
- Modify: `tests/ten_minute_m2_reconstructed_pretrain.rs`

**Steps:**

1. Write failing tests proving all three candidates train, use 2,000 initial/500 fold/6 embargo policy, remain non-actionable and retain historical OOS blocker.
2. Run the focused test and verify failure because the pretraining API is absent.
3. Implement `pretrain_reconstructed_candidates`, input manifest identity and aggregate report with coefficients, preprocessing and candidate metrics.
4. Verify determinism by running the same fixture twice and comparing reports/model versions.
5. Commit the training workflow.

### Task 3: Add isolated research CLI

**Files:**
- Modify: `crates/trading-research/src/command_cli/subcommands.rs`
- Modify: `crates/trading-research/src/command_dispatch/ten_minute/m2.rs`
- Modify: `tests/ten_minute_m2_cli.rs`

**Steps:**

1. Write failing CLI tests for `pretrain-reconstructed --dataset --output-dir --seed`, existing-output rejection and research-only wording.
2. Run `cargo test --test ten_minute_m2_cli pretrain_reconstructed -- --nocapture` and verify the subcommand is missing.
3. Implement dispatch through `trading_infra::storage::directory_publish::publish_new_directory`, writing three models, `training_report.json` and `pretraining_manifest.json`.
4. Run CLI tests and confirm no Future OOS path is accepted or read.
5. Commit the CLI batch.

### Task 4: Run the real 90-day pretraining experiment

**Files:**
- No source changes expected.

**Steps:**

1. Build `trading_research` release binary.
2. Hash current M2/M3 model and Future OOS state files.
3. Run `ten-minute-m2 pretrain-reconstructed` against the audited 90-day dataset and a new output directory under `artifacts/research_runs/`.
4. Inspect all candidate metrics, coefficients, coverage, blockers and source hashes.
5. Re-hash current live artifacts and require byte equality.

### Task 5: Full regression and handoff

**Files:**
- No source changes expected.

**Steps:**

1. Run `python3 scripts/tests/test_binance_vision_replay.py`.
2. Run `cargo fmt --check`.
3. Run `cargo check --workspace --all-targets`.
4. Run `cargo test --workspace --all-targets` with local test sockets permitted.
5. Inspect `git diff --check`, commit the final batch, and report historical metrics without claiming Future OOS improvement.
