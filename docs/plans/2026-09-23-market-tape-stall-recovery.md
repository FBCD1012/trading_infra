# Market Tape Stall Recovery Implementation Plan

> **For Claude:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task.

**Goal:** Make one-second market-tape commit stalls recoverable without releasing uncommitted frames, and produce enough phase evidence to distinguish filesystem sync latency from thread scheduling pauses.

**Architecture:** Keep each feed's ordered writer and durable-before-consume contract. Reclassify `max_uncommitted_age` as a health SLA inside an accepted writer batch, add batch phase diagnostics and thread CPU attribution, and retain fail-closed behavior for genuine I/O, integrity, disk-budget, channel, and byte-budget failures.

**Tech Stack:** Rust, Tokio MPSC/oneshot, standard filesystem I/O and atomics, `tracing`, macOS/POSIX thread CPU clocks, Cargo integration tests.

---

### Task 1: Specify recoverable deadline behavior

**Files:**
- Modify: `crates/trading-infra/tests/market_tape.rs`

**Step 1: Write the failing test**

Replace the old test that expects a one-millisecond age objective to permanently close the stream. The new test must start a generation, append ordered frames, wait for their completions, read them back in order, and assert that health reports at least one deadline breach with no fatal error.

**Step 2: Run the focused test to verify it fails**

Run: `cargo test -p trading-infra --test market_tape uncommitted_age_deadline_degrades_without_losing_committed_frames -- --exact`

Expected: FAIL because the current writer treats the exceeded age as fatal.

**Step 3: Implement the minimal semantic change**

Modify `crates/trading-infra/src/market_tape.rs` so an accepted batch is written and synced even after its age objective is exceeded. Record a deadline breach after successful sync instead of returning an error.

**Step 4: Run the focused test to verify it passes**

Run the same focused command and expect PASS.

**Step 5: Commit**

Commit the test and minimal semantic fix.

### Task 2: Prove durable-before-consume during a late commit

**Files:**
- Modify: `crates/trading-infra/tests/market_tape.rs`
- Modify: `crates/trading-infra/src/market_tape.rs`

**Step 1: Write the failing test**

Use a deterministic test-only commit delay at the sync boundary. Assert that `next_committed()` cannot return the frame during the delay, then returns it after sync and preserves sequence order.

**Step 2: Run the focused test to verify it fails**

Run the named integration test and confirm the missing test seam or behavior causes the expected failure.

**Step 3: Add the smallest deterministic test seam**

Add a test-only setting or internal hook that delays the writer before `sync_data()` without changing production defaults. Do not add a public runtime feature that is not needed outside tests.

**Step 4: Run the focused test to verify it passes**

Verify the reader remains blocked until durability advances.

**Step 5: Commit**

Commit the durability-order regression test and seam.

### Task 3: Add phase and CPU diagnostics

**Files:**
- Modify: `crates/trading-infra/src/market_tape.rs`
- Modify: `crates/trading-infra/tests/market_tape.rs`

**Step 1: Write failing assertions**

Extend health/test coverage for deadline breach count, last/max accepted-frame age, total wall time, and phase timing consistency. Verify a deadline breach does not populate `fatal_error`.

**Step 2: Run tests and verify RED**

Run the focused market-tape test target and confirm fields/behavior are missing.

**Step 3: Implement timing capture**

Create a batch outcome carrying durable offset/sequence plus queue age, rotation, write, sync, bookkeeping, wall, and thread CPU measurements. Emit these fields through `market.tape.commit_slow` and expose the stable health counters. Keep nested timings explicitly identified and do not sum overlapping values.

**Step 4: Run tests and verify GREEN**

Run `cargo test -p trading-infra --test market_tape` and expect all non-ignored tests to pass.

**Step 5: Commit**

Commit observability fields and tests.

### Task 4: Preserve hard-failure boundaries

**Files:**
- Modify: `crates/trading-infra/tests/market_tape.rs`
- Modify: `crates/trading-infra/src/market_tape.rs`

**Step 1: Add or tighten failure tests**

Verify checksum corruption and protected storage-budget exhaustion still fail closed. Add a focused assertion that a latency breach is not counted as a sync error while an actual writer failure is.

**Step 2: Run focused tests and verify RED if semantics are mixed**

Run the affected named tests.

**Step 3: Separate failure accounting**

Ensure `sync_errors` is not used for successful-but-late commits. Keep fatal error propagation and per-feed isolation unchanged.

**Step 4: Run focused tests and verify GREEN**

Run all market-tape tests.

**Step 5: Commit**

Commit hard-failure accounting corrections.

### Task 5: Verify affected crates and workspace

**Files:**
- Modify only if verification reveals a regression.

**Step 1: Format**

Run: `cargo fmt --all -- --check`

**Step 2: Run Infra tests**

Run: `cargo test -p trading-infra`

**Step 3: Run Runtime tests**

Run: `cargo test -p trading-runtime`

**Step 4: Check all targets**

Run: `cargo check --workspace --all-targets`

**Step 5: Run workspace tests**

Run: `cargo test --workspace`

**Step 6: Record evidence**

Document exact test results and note that live validation requires restarting the operator's current collector; do not stop or promote a live process without explicit authority.

### Task 6: Make fatal writer shutdown explicit

**Files:**
- Modify: `crates/trading-infra/src/market_tape.rs`

**Steps:**

1. Add a regression test proving an externally failed idle writer wakes and exits promptly.
2. Keep the byte semaphore as the hard memory bound and use a non-blocking command channel so an abort command cannot be starved by a full bounded channel.
3. Separate "fatal requested" from "writer exited"; only the writer thread sets `closed`.
4. Make shutdown join failed writers and report their original failure instead of waiting for an impossible durability catch-up.

### Task 7: Roll back rejected batches and classify failures

**Files:**
- Modify: `crates/trading-infra/src/market_tape.rs`
- Modify: `crates/trading-infra/tests/market_tape.rs`

**Steps:**

1. Inject a deterministic sync failure after bytes are written.
2. Prove the active file returns to its previous durable offset and the failed frame is never published.
3. Persist the rollback before closing the failed stream.
4. Split backpressure, write, sync, archive, and shutdown counters so `sync_errors` means an actual sync-stage failure.
5. Clear the oldest-uncommitted marker when queued commands are rejected during failure draining.

### Task 8: Attribute CPU time per commit phase

**Files:**
- Modify: `crates/trading-infra/src/market_tape.rs`
- Modify: `crates/trading-infra/tests/market_tape.rs`

**Steps:**

1. Record thread CPU alongside wall time for collect, rotate, write, sync, and bookkeeping.
2. Expose the phase CPU values in health snapshots.
3. Include the same values in `market.tape.commit_slow` so live evidence can separate filesystem latency from scheduler pauses.
