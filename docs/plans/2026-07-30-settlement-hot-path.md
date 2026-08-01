# Settlement Hot Path Implementation Plan

> **For Claude:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task.

**Goal:** Remove settlement-database amplification from the realtime market loop without changing settlement outcomes.

**Architecture:** Deduplicate overlapping snapshot batches with an in-process aggregate-trade watermark, then process all new ordered trades in one SQLite transaction. Update extrema set-wise, load only due tasks through the existing `(state, target_ts_ms)` index, and resolve those tasks without re-querying them.

**Tech Stack:** Rust, rusqlite/SQLite WAL, Tokio runtime, Cargo tests.

---

### Task 1: Prove future tasks stay off the due path

**Files:**
- Modify: `tests/settlement_engine.rs`

1. Register one due task and one far-future task.
2. Corrupt only the future task payload to make accidental deserialization observable.
3. Observe a trade that resolves the due task.
4. Run the focused test and verify the current implementation fails while parsing the future payload.

### Task 2: Batch observation in the store

**Files:**
- Modify: `src/settlement/store.rs`
- Modify: `src/settlement/engine.rs`

1. Add a kernel watermark that rejects aggregate-trade ids already consumed in this process.
2. Add a store operation that opens one transaction for one new trade batch.
3. Update eligible extrema using a set-based SQL statement.
4. Select only `state = 'armed'`, `created_at_ms <= event_ts_ms`, and `target_ts_ms <= event_ts_ms`.
5. Resolve selected tasks using their already-loaded rows in the same transaction.
6. Replace the nested task loop in the kernel with the batch store operation.

### Task 3: Verify behavior and runtime safety

**Files:**
- Test: `tests/settlement_engine.rs`
- Test: `tests/settlement_end_to_end.rs`
- Test: `tests/settlement_trace.rs`

1. Run the new regression test and verify it passes.
2. Run all settlement-focused tests.
3. Run `cargo fmt --check`.
4. Run `cargo test`.
5. Inspect the diff to confirm no strategy rule, freshness threshold, CSV schema, database data, or settlement contract changed.
