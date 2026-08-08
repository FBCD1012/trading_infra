# Crowd Entry Neutral Probability Implementation Plan

> **For Claude:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task.

**Goal:** Keep the Crowd Entry realtime pipeline alive when a ready Monte Carlo estimate has equal LONG and SHORT crowd probabilities.

**Architecture:** Detect the neutral distribution at the runtime registration boundary before constructing direction-dependent path context. Return `Ok(None)` for that observation so registration is skipped and the event loop continues, while preserving strict direction invariants inside `ContractCandidate`.

**Tech Stack:** Rust, anyhow, Cargo tests.

---

### Task 1: Reproduce the fatal neutral observation

**Files:**
- Modify: `src/crowd_entry/runtime.rs`

**Step 1: Write the failing test**

Add a focused runtime test that feeds a ready estimate with equal
`p_crowd_long` and `p_crowd_short` through a small registration-gate helper and
asserts that it returns no directional probabilities rather than an error.

**Step 2: Run test to verify it fails**

Run: `cargo test crowd_entry::runtime::tests::tied_base_crowd_probabilities_skip_directional_path_simulation -- --exact --nocapture`

Expected: FAIL because the neutral gate helper does not exist or returns the current fatal error.

### Task 2: Implement neutral handling

**Files:**
- Modify: `src/crowd_entry/runtime.rs`

**Step 1: Write minimal implementation**

Extract the ready estimate probabilities and return `Ok(None)` when
`leading_direction()` is `None`. For a leading direction, apply the same
probabilities and continue with the existing path simulation unchanged.

**Step 2: Run focused tests**

Run: `cargo test crowd_entry::runtime::tests::tied_base_crowd_probabilities_skip_directional_path_simulation -- --exact --nocapture`

Expected: PASS.

Run: `cargo test crowd_entry::runtime -- --nocapture`

Expected: all Crowd Entry runtime tests pass.

### Task 3: Verify and commit

**Files:**
- Modify: `src/crowd_entry/runtime.rs`
- Add: `docs/plans/2026-08-08-crowd-entry-neutral-probability-design.md`
- Add: `docs/plans/2026-08-08-crowd-entry-neutral-probability.md`

**Step 1: Verify formatting and complete suite**

Run: `cargo fmt --check && git diff --check && cargo test`

Expected: exit code 0; research tests that require large historical caches may remain ignored.

**Step 2: Build release binary**

Run: `cargo build --release`

Expected: exit code 0.

**Step 3: Commit**

Commit the design, plan, regression test, and minimal runtime fix together with
message `fix: keep Crowd Entry alive on neutral probability`.
