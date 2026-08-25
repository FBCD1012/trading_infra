# Path Risk V2 Path-Only Launcher Implementation Plan

> **For Claude:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task.

**Goal:** Make `start_path_risk_v2_live_oos.sh` start only the Path Risk V2 Future OOS lifecycle.

**Architecture:** Remove backend ownership and health orchestration from the launcher. Keep it as a thin wrapper over the existing Future OOS launcher, with non-blocking warnings for missing input tapes.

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

1. Remove config, bind, startup timeout, health URL, supervisor startup, and backend ownership.
2. Add warnings when feature or settlement tapes do not exist, while retaining the lower-level OOS input validation.
3. Preserve signal-safe cleanup of the OOS subprocess only.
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
