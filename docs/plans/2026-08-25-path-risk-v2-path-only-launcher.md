# Path Risk V2 Path-Only Launcher Implementation Plan

> **For Claude:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task.

**Goal:** Make `start_path_risk_v2_live_oos.sh` run the complete minimal Path Risk V2 feature/settlement producer and Future OOS lifecycle.

**Architecture:** Start or reuse only `trading_system liquidity-serve` as the Path Risk feature/settlement producer, then run the existing Future OOS launcher. Explicitly forbid the full research supervisor, Polymarket and strategy Runtime.

**Tech Stack:** Bash, Rust integration tests.

---

### Task 1: Lock the path-only contract

**Files:**
- Modify: `tests/start_ten_minute_path_risk_v2_future_oos_script.rs`

1. Replace the old assertion that requires supervisor ownership with assertions that forbid supervisor, health, backend ownership, and process-tree cleanup references.
2. Assert that the launcher still delegates to the Future OOS launcher and preserves all model/data arguments.
3. Run `cargo test --test start_ten_minute_path_risk_v2_future_oos_script live_oos_launcher -- --nocapture` and verify it fails against the old implementation.

### Task 2: Reduce the launcher to Path Risk only

**Files:**
- Modify: `scripts/start_path_risk_v2_live_oos.sh`

1. Keep config, bind, startup timeout and health orchestration, but directly start only `liquidity-serve` rather than the research supervisor.
2. Validate that Path Risk V2 feature tape collection is enabled in the selected config.
3. Preserve signal-safe cleanup of the OOS subprocess and an owned minimal feature producer.
4. Run `bash -n scripts/start_path_risk_v2_live_oos.sh`.
5. Run the focused Rust test and verify it passes.

### Task 3: Regression and commit

**Files:**
- Verify: `scripts/start_path_risk_v2_live_oos.sh`
- Verify: `tests/start_ten_minute_path_risk_v2_future_oos_script.rs`

1. Run the complete Path Risk launcher integration test target.
2. Run `cargo fmt --check`.
3. Review `git diff --check` and the scoped diff.
4. Commit the design, plan, tests, and implementation as one isolated launcher behavior change.
