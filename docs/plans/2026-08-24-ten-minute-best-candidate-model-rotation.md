# Ten-minute Best-candidate Model Rotation Implementation Plan

> **For Claude:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task.

**Goal:** Activate reconstructed-pretraining M2-Z and M3 models in a new isolated Future OOS generation while preserving the old generation for rollback.

**Architecture:** Make the frozen candidate list identity-driven instead of hard-coded to all three candidates. Initialize a new `v3` output directory containing only M2-Z and M3, then align all default launch and display paths with that generation.

**Tech Stack:** Rust, Serde JSON, Bash launchers, Cargo integration tests, SHA-256 artifact verification.

---

### Task 1: Lock the two-candidate identity contract

**Files:**
- Modify: `tests/ten_minute_m2_future_oos.rs`
- Modify: `tests/ten_minute_m2_live_shadow.rs`

1. Add a test that constructs M2-Z and M3 models only and expects identity construction, initialization, reload, scoring, and reporting to succeed.
2. Add a live-shadow test that omits the momentum artifact and expects only the two selected candidate states.
3. Run the focused tests and verify they fail because the implementation requires `M2Candidate::ALL`.
4. Commit the failing contract tests only after recording the expected failure.

### Task 2: Make OOS and live shadow identity-driven

**Files:**
- Modify: `crates/trading-research/src/ten_minute_m2/future_oos.rs`
- Modify: `crates/trading-research/src/ten_minute_m2/live_shadow.rs`
- Modify: `crates/trading-research/src/ten_minute_m2/future_oos/report.rs` if required

1. Replace the exact-three validation with non-empty, unique-candidate validation.
2. Load live models by iterating `identity.models` and fail closed on any stored identity mismatch.
3. Keep the existing schema and serialization fields unchanged.
4. Run the focused tests and verify both new subset tests and existing full-set tests pass.
5. Commit the identity-driven model-set implementation.

### Task 3: Align launcher defaults with generation v3

**Files:**
- Modify: `tests/start_services_script.rs`
- Modify: `scripts/tests/test_ten_minute_m2_future_oos_launcher.sh`
- Modify: `scripts/start_ten_minute_m2_future_oos.sh`
- Modify: `scripts/start_ten_minute_m2_shadow.sh`
- Modify: `scripts/start_ten_minute_pricing_display.sh`
- Modify: `scripts/start_ten_minute_m4_future_oos.sh`

1. Change tests first to require `ten_minute_m2_future_oos_v3` and to accept a two-file model directory.
2. Run the launcher tests and verify the old defaults fail.
3. Update all defaults together so OOS, shadow, display, and M4 consume the same generation.
4. Run shell and Rust launcher tests and commit the path switch.

### Task 4: Initialize the real v3 generation

**Files:**
- Create runtime artifacts under: `/Users/dongqing/trading_system/logs/ten_minute_m2_future_oos_v3`
- Read models from: `/Users/dongqing/trading_system/artifacts/research_runs/ten_minute_reconstructed_pretrain_20260524_20260821_v2`

1. Verify no live M2/M3 supervisor owns the target paths; stop only matching research processes if necessary.
2. Record old and new artifact hashes in a runtime rotation manifest.
3. Build the release research binary.
4. Initialize v3 with only `m2_z_only.v2.json` and `m3_distance_shadow.v2.json` staged in a temporary model directory.
5. Verify the persisted identity contains exactly the two expected model versions and the new directory begins with zero Future OOS events.

### Task 5: Verify and hand off

**Files:**
- Verify all files changed above.

1. Run `cargo fmt --check`.
2. Run focused M2 Future OOS, live-shadow, CLI, and launcher tests.
3. Run `cargo check --workspace --all-targets`.
4. Run `cargo test --workspace --all-targets`.
5. Confirm v2 hashes are unchanged and v3 model hashes match the reconstructed-pretraining artifacts.
6. Report the new model versions, startup command, rollback command, and whether any research process was restarted.
