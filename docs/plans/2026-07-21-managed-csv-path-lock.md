# Managed CSV Path Lock Implementation Plan

> **For Claude:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task.

**Goal:** Serialize managed CSV append and active-file rename per path without moving gzip back onto the market-data hot path.

**Architecture:** Add a process-local path lock registry in `src/storage.rs`. The unified CSV writer and rotation function share this lock; rotation returns the raw archive after releasing the lock, then compresses it in the existing blocking worker.

**Tech Stack:** Rust standard library synchronization, Tokio blocking worker, existing CSV writer and gzip rotation.

---

### Task 1: Reproduce The Race Boundary

**Files:**
- Modify: `src/app/csv_writer.rs`
- Test: `src/app/csv_writer.rs`

**Steps:**

1. Add a test that holds the managed path lock and starts an append on another thread.
2. Assert the append cannot complete while the lock is held.
3. Release the lock and assert the row is written.
4. Run `cargo test app::csv_writer::tests::managed_path_lock_blocks_csv_append -- --nocapture` and confirm RED before production changes.

### Task 2: Share The Lock With Rotation

**Files:**
- Modify: `src/storage.rs`
- Modify: `src/app/csv_writer.rs`
- Test: `tests/microstructure_upgrade.rs`

**Steps:**

1. Add a test that holds the path lock while managed rotation starts.
2. Assert no archive is created until the lock is released.
3. Implement a normalized-path lock registry and a scoped `with_managed_path_lock` helper.
4. Wrap unified CSV append operations in the helper.
5. Wrap metadata, archive shifting, and active rename in the same helper.
6. Compress the returned raw archive only after the helper releases the lock.
7. Verify the focused append and storage tests pass.

### Task 3: End-To-End Integrity Verification

**Files:**
- Test: `src/app/tests/microstructure_samples.rs`
- Test: `tests/microstructure_upgrade.rs`

**Steps:**

1. Verify legacy-header rotation remains compatible.
2. Verify background storage maintenance still creates `.1.gz` without blocking the caller.
3. Run `cargo fmt --all -- --check`.
4. Run `cargo test --quiet`.
5. Run `cargo clippy --all-targets --message-format short` and report remaining pre-existing warnings separately.
