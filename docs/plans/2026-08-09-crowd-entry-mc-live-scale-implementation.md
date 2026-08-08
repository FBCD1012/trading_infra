# Crowd Entry Monte Carlo Live-Scale Direction Implementation Plan

> **For Claude:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task.

**Goal:** Prevent healthy live Crowd Entry simulations from collapsing mechanically to 50/50 by using executable near-touch depth and a bounded, decaying observed-price drift.

**Architecture:** Keep ingestion in `crowd_entry/runtime.rs` and simulation behavior in `crowd_entry/monte_carlo.rs`. Preserve centered residual noise, add an audited drift parameter, prefer the nearest valid monitored depth band, and version the changed simulation protocol.

**Tech Stack:** Rust, serde, existing Crowd Entry runtime and Monte Carlo modules, Cargo tests.

---

### Task 1: Capture live-scale failures

**Files:**
- Modify: `src/crowd_entry/monte_carlo.rs`
- Modify: `src/crowd_entry/runtime.rs`

**Step 1:** Add a simulator test with realistic book depth showing aligned recent price response should produce a material directional probability.

**Step 2:** Add a runtime test showing the nearest valid depth band must win over full-book depth.

**Step 3:** Run the two focused tests and verify they fail for the expected live-scale and depth-selection reasons.

### Task 2: Correct the simulation inputs and dynamics

**Files:**
- Modify: `src/crowd_entry/monte_carlo.rs`
- Modify: `src/crowd_entry/runtime.rs`

**Step 1:** Add a backward-compatible audited recent-price drift field to the Monte Carlo parameter snapshot.

**Step 2:** Apply the bounded drift with exponential decay at every simulation step while leaving residuals centered.

**Step 3:** Prefer the nearest positive monitored depth band and retain the existing full-book fallback.

**Step 4:** Advance the Monte Carlo protocol to v3.

**Step 5:** Run the focused tests and verify they pass.

### Task 3: Protect neutrality and compatibility

**Files:**
- Modify: `src/crowd_entry/monte_carlo.rs`

**Step 1:** Add or update tests proving balanced flow with flat price remains near neutral.

**Step 2:** Add or update deserialization coverage proving older snapshots default the new drift field safely.

**Step 3:** Run all Crowd Entry tests.

### Task 4: Verify and commit

**Files:**
- Verify all modified files.

**Step 1:** Run `cargo fmt --check`.

**Step 2:** Run `cargo test`.

**Step 3:** Inspect `git diff --check`, `git diff`, and `git status --short` without touching unrelated artifacts.

**Step 4:** Commit the focused repair on the current main branch.

