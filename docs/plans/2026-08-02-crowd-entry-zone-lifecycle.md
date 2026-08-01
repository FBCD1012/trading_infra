# Crowd Entry Zone Lifecycle Fix Implementation Plan

> **For Claude:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task.

**Goal:** Prevent opposite directions from registering twice for one zone/window and emit liquidity pause logs only on state transitions.

**Architecture:** Keep directional forecast IDs for compatibility, but add zone-level registration ownership inside `ForecastBook` and persisted zone-level deduplication inside `ForecastRecorder`. Add a small execution-grade transition state to the command-local runtime so repeated degraded snapshots are silent.

**Tech Stack:** Rust 2024, Tokio, existing Crowd Entry state planning, CSV recorder, settlement kernel.

---

### Task 1: Freeze one registration per zone

**Files:**
- Modify: `src/crowd_entry/forecast.rs`

1. Add a failing test that registers LONG and then presents eligible SHORT for the same `ZoneId`; expect `PathUpdated`, one registration, and the original registered direction to remain LONG.
2. Run `cargo test --lib direction_reversal_updates_path_without_second_registration` and confirm failure.
3. Add a `registered_by_zone: HashMap<ZoneId, ForecastId>` index. Route later observations for a registered zone to its existing record while preserving `registered.draft`.
4. Run `cargo test --lib crowd_entry::forecast::tests` and confirm all pass.
5. Commit the state-planning change.

### Task 2: Enforce zone deduplication across restarts

**Files:**
- Modify: `src/crowd_entry/recorder.rs`
- Modify: `src/crowd_entry/runtime.rs`

1. Add a failing recorder test with legacy LONG and SHORT forecast IDs sharing one `zone_id`; reopen the recorder and assert that the zone is already registered.
2. Run `cargo test --lib recorder_reloads_registered_zone_identity` and confirm failure.
3. Load both forecast IDs and zone IDs from the CSV. Expose a read-only `contains_zone_id` check and refuse a second row for an existing zone.
4. Check the persisted zone before settlement registration in the runtime so restart chatter cannot create another settlement task.
5. Run recorder, forecast, settlement, and process tests; commit.

### Task 3: Throttle execution-grade state logs

**Files:**
- Modify: `src/crowd_entry/runtime.rs`

1. Add a failing pure-state test for `ready -> degraded -> degraded -> ready`, expecting only `Paused` then `Resumed` transitions.
2. Run the focused test and confirm failure.
3. Store command-local execution-grade state and print only on transition. Keep registration blocked for every degraded snapshot.
4. Run Crowd Entry module and process tests; commit.

### Task 4: Verify and publish

1. Run `cargo fmt --check` and `git diff --check`.
2. Run `cargo test -- --format terse`; record exact pass/fail/ignored counts.
3. Apply the commits to a clean worktree based on latest `origin/main`, rerun the full suite, and push non-force to `main`.
4. Leave the user's running services and dirty main workspace untouched.
