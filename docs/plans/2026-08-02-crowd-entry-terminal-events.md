# Crowd Entry Terminal Events Implementation Plan

> **For Claude:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task.

**Goal:** Make Crowd Entry terminal output concise, Chinese, state-aware, and unambiguous about registration versus observation.

**Architecture:** Centralize user-facing strings in `crowd_entry/display.rs`. Keep small command-local display state in the runtime to suppress repeated conflict and path lines without changing the forecast state engine.

**Tech Stack:** Rust 2024, existing Crowd Entry runtime and tests.

---

### Task 1: Define Chinese event formatters

**Files:**
- Modify: `src/crowd_entry/display.rs`

1. Add failing tests for ready, paused, resumed, registered, conflict, reversal, and exit lines.
2. Run `cargo test --lib crowd_entry::display::tests` and confirm failure.
3. Implement one formatter per event; conflict must contain `不登记`, reversal must contain `只更新路径`, and score values must remain labelled as scores rather than probabilities.
4. Run the display tests and commit.

### Task 2: Emit one event per state change

**Files:**
- Modify: `src/crowd_entry/runtime.rs`

1. Add failing pure-state tests proving repeated conflict is silent and repeated latest direction is silent.
2. Add a `ZoneDisplayState` map keyed by `ZoneId` to the command-local runtime.
3. Replace raw startup, pause/resume, registered, conflict, reversal, and exit strings with display formatters.
4. Emit one conflict line instead of iterating over LONG and SHORT records.
5. Run Crowd Entry module and process tests; commit.

### Task 3: Verify and publish

1. Run `cargo fmt --check`, `git diff --check`, and the full Rust suite.
2. Apply the commits to a clean worktree based on latest `origin/main`.
3. Rerun the full suite and push non-force to `main` only when all tests pass.
4. Preserve the user's running services and dirty primary worktree.
