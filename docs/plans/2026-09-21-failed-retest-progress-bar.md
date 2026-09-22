# Failed-Retest Independent Episode Progress Bar Implementation Plan

> **For Claude:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task.

**Goal:** Display a third CLI progress bar whose numerator is the number of independently settled failed-retest episodes.

**Architecture:** Derive the count in the research binary from the authoritative settlement projection by deduplicating settlement `episode_id` values. Pass the count through the existing display snapshot and render it with the existing clamped 1,000-sample progress-bar helper; keep event-state counters as annotations.

**Tech Stack:** Rust, serde-backed research ledgers, existing terminal renderer, Cargo tests.

---

### Task 1: Specify the renderer contract

**Files:**
- Modify: `crates/trading-research/src/shock_candidate_oos.rs`

**Step 1: Write the failing test**

Extend the four-line CLI snapshot test with `settled_episodes: 142` and require the third line to contain the clamped bar, `142/1000 14.2%`, and the existing state counters.

**Step 2: Run test to verify it fails**

Run: `cargo test -p trading-research shock_candidate_oos::tests::cli_progress_is_four_lines_without_terminal_control_codes -- --exact`

Expected: FAIL because `FailedRetestProgressSnapshot` has no independent settled-episode count and the renderer has no third bar.

**Step 3: Write minimal implementation**

Add `settled_episodes` to `FailedRetestProgressSnapshot`, reuse `progress_bar`, and render the third line without changing the four-line terminal frame.

**Step 4: Run test to verify it passes**

Run the focused command again. Expected: PASS.

### Task 2: Specify independent episode deduplication

**Files:**
- Modify: `crates/trading-research/src/bin/shock_candidate_oos.rs`

**Step 1: Write the failing test**

Add a pure helper test showing that multiple settled checkpoints from one episode count once while settlements from two episode IDs count twice.

**Step 2: Run test to verify it fails**

Run the focused binary test. Expected: FAIL because the helper does not exist.

**Step 3: Write minimal implementation**

Deduplicate `FailedRetestSettlementV1::episode_id` values with a `BTreeSet` and populate `settled_episodes` from that count.

**Step 4: Run test to verify it passes**

Run the focused binary test. Expected: PASS.

### Task 3: Regression verification

**Files:**
- Verify: `crates/trading-research/src/shock_candidate_oos.rs`
- Verify: `crates/trading-research/src/bin/shock_candidate_oos.rs`

**Step 1: Run focused test groups**

Run the CLI progress tests and failed-retest tests. Expected: PASS.

**Step 2: Check formatting and compilation**

Run `cargo fmt --all -- --check` and `cargo check -p trading-research --bin shock_candidate_oos`. Expected: PASS.

**Step 3: Inspect scope**

Confirm the diff changes only the approved display/statistics path and plan documents, without changing model, trigger, data quality, or settlement behavior.
