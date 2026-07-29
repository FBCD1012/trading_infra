# Prioritize Ten-Minute Governance Implementation Plan

> **For Claude:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task.

**Goal:** Persist ten-minute model validation before starting the expensive as-of reversal report.

**Architecture:** Preserve the single watcher and its existing error handling. Reorder only the ten-minute candidate block so it runs after the forward edge report and before the as-of report.

**Tech Stack:** Bash orchestration, Rust integration tests.

---

### Task 1: Lock the required report order

**Files:**
- Modify: `tests/start_services_script.rs`

**Step 1:** Add a test assertion that locates the ten-minute candidate block and
the as-of block and requires the candidate block to occur first.

**Step 2:** Run:

```bash
cargo test --test start_services_script microstructure_edge_watcher_updates_ten_minute_candidate_freeze_pipeline
```

Expected: FAIL because the current watcher runs as-of first.

### Task 2: Reorder the watcher

**Files:**
- Modify: `scripts/watch_microstructure_edge.sh`

**Step 1:** Move the existing ten-minute candidate block immediately after the
forward edge report block.

**Step 2:** Keep its current logging and continue-on-failure behavior unchanged.

**Step 3:** Run the focused test and `bash -n scripts/watch_microstructure_edge.sh`.

Expected: PASS.

### Task 3: Verify the repository

Run:

```bash
cargo fmt --check
cargo test
git diff --check
```

Expected: all commands succeed.
