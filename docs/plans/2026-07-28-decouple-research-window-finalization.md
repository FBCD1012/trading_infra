# Decouple Research Window Finalization Implementation Plan

> **For Claude:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task.

**Goal:** Keep two-hour research windows continuous while finalizing prior windows through a crash-recoverable background queue.

**Architecture:** `watch_microstructure_edge.sh` remains the window scheduler but no longer waits for settlement or report completion. It atomically enqueues immutable window jobs and starts a background finalization worker; core governance remains ordered, while the expensive as-of report uses a separate single-instance background lock.

**Tech Stack:** Bash orchestration, filesystem queue, Rust integration tests.

---

### Task 1: Lock continuous scheduling and queue behavior

**Files:**
- Modify: `tests/start_services_script.rs`

**Step 1:** Add assertions for atomic queue writes, queued/running recovery, and
the absence of a settlement wait in the scheduler loop.

**Step 2:** Add assertions that as-of execution is backgrounded behind a
single-instance lock and core governance appears before it.

**Step 3:** Run:

```bash
cargo test --test start_services_script microstructure_edge_watcher
```

Expected: FAIL because the scheduler still finalizes reports inline.

### Task 2: Add the persistent finalization queue

**Files:**
- Modify: `scripts/watch_microstructure_edge.sh`

**Step 1:** Add configurable queue, completed, failed, and lock paths.

**Step 2:** Add atomic `enqueue_report_job`, orphan recovery, and bounded queue
maintenance helpers.

**Step 3:** Add a worker loop that claims due jobs and invokes the existing core
report functions with the captured window context.

**Step 4:** Move as-of execution behind a PID-based single-instance background
launcher.

**Step 5:** Run:

```bash
bash -n scripts/watch_microstructure_edge.sh
cargo test --test start_services_script microstructure_edge_watcher
```

Expected: PASS.

### Task 3: Advance windows without settlement blocking

**Files:**
- Modify: `scripts/watch_microstructure_edge.sh`
- Test: `tests/start_services_script.rs`

**Step 1:** At window end, enqueue the completed window and immediately advance
the scheduler to the next slot.

**Step 2:** Permit the exact adjacent slot to transition directly into
`collecting` without being treated as historical backfill.

**Step 3:** Ensure cleanup stops the local worker without terminating detached
as-of work.

**Step 4:** Run the focused tests and Bash syntax check.

Expected: PASS.

### Task 4: Verify the repository and runtime contract

**Files:**
- Verify only

**Step 1:** Run:

```bash
cargo fmt --check
cargo test --test start_services_script
cargo test
git diff --check
```

Expected: all commands succeed.

**Step 2:** Restart only the research watcher through the existing supervisor and
verify logs show the next window scheduled immediately while the previous job is
queued for settlement.
