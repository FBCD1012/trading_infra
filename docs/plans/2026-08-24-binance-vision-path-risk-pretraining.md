# Binance Vision Path Risk Pretraining Implementation Plan

> **For Claude:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task.

**Goal:** Build and run an isolated, non-actionable Path Risk historical pretraining pipeline from verified Binance Vision BTCUSDT aggregate trades.

**Architecture:** Extend the existing causal replay producer with a separate path-dataset output that streams full aggregate trades, compresses each future path to chronological record extrema, and preserves the current Path Risk feature interface. Add a research-only Rust loader and CLI command that reuse the existing Path Risk trainer, write immutable artifacts, and hard-block execution until independent Future OOS validation.

**Tech Stack:** Python 3 standard library (`csv`, `zipfile`, `hashlib`), Rust/Serde/Clap, existing Path Risk training and atomic-storage modules.

---

### Task 1: Lock the reconstructed path protocol

**Files:**
- Modify: `scripts/tests/test_binance_vision_replay.py`
- Modify: `scripts/lib/binance_vision_replay.py`

1. Write failing Python tests for record-extrema compression, deterministic same-timestamp ordering, M2/M3 path boundaries, and checksum provenance.
2. Run `python3 -m unittest scripts.tests.test_binance_vision_replay` and verify the new tests fail because the path protocol is absent.
3. Add `ten_minute_binance_vision_path_replay.v1` payload construction and exact record-extrema compression.
4. Re-run the focused Python tests and verify they pass.
5. Commit the producer protocol independently.

### Task 2: Generate the immutable 90-day path dataset

**Files:**
- Modify: `scripts/build_ten_minute_binance_vision_replay.py`
- Test: `scripts/tests/test_binance_vision_replay.py`

1. Write a failing CLI-level test requiring an explicit `--path-output-dir`, no overwrite, and verified full aggTrade loading.
2. Verify the test fails before implementation.
3. Add a separate full-trade path mode while preserving the existing compact M2/M3 replay behavior.
4. Generate an immutable dataset under `artifacts/research_runs/ten_minute_binance_vision_path_replay_20260524_20260821_v1` using already cached verified archives; download only missing official archives and validate every checksum.
5. Audit event count, two-phase completeness, time ordering, path bounds, source hashes, and output size.
6. Commit the builder and tests; do not commit large generated data unless already governed by repository policy.

### Task 3: Add the fail-closed Rust reconstructed loader

**Files:**
- Create: `crates/trading-research/src/ten_minute_path_risk/reconstructed_pretrain.rs`
- Modify: `crates/trading-research/src/ten_minute_path_risk/mod.rs`

1. Write Rust tests for correct conversion into `PathRiskDataset`, 12-field compatibility, price-only values, missing liquidity values, duplicate events, invalid schemas, non-causal paths, and non-actionable state.
2. Run the focused tests and verify the loader tests fail because the module/API does not exist.
3. Implement the minimal loader and source identity hashing.
4. Re-run the focused tests and verify they pass.
5. Commit the loader independently.

### Task 4: Add the isolated research command

**Files:**
- Modify: `crates/trading-research/src/command_cli/subcommands.rs`
- Modify: `crates/trading-research/src/command_dispatch/ten_minute/path_risk.rs`
- Modify: `crates/trading-research/src/ten_minute_path_risk/artifact.rs`

1. Write failing parsing and dispatch tests for `ten-minute-path-risk pretrain-reconstructed --dataset ... --source-manifest ... --output-dir ...`.
2. Verify failure before implementation.
3. Add the subcommand, immutable output publishing, explicit reconstructed blockers, and compact research-only status output.
4. Re-run focused command and artifact tests.
5. Commit the command independently.

### Task 5: Run historical training and compare quality

**Files:**
- Generate: `artifacts/research_runs/ten_minute_path_risk_reconstructed_pretrain_20260824_v1/*`

1. Build `trading_research` in release mode.
2. Run the new command with 12,727 reconstructed events, a six-event embargo, and the existing L2 grid.
3. Verify the output artifact is non-actionable and cannot overwrite an existing directory.
4. Compare M2/M3 holdout metrics against their constant path baselines and the current small-sample report.
5. Report sample coverage, metric changes, blockers, and whether the candidate deserves Future OOS collection; do not promote it.

### Task 6: Full verification

1. Run `cargo fmt --check`.
2. Run focused Python and Rust tests.
3. Run `cargo check --workspace --all-targets`.
4. Run `cargo test --workspace --all-targets`.
5. Inspect `git diff --check` and `git status --short` to ensure existing user data remains untouched.
6. Commit the verified training pipeline and provide the exact rerun command plus artifact locations.

