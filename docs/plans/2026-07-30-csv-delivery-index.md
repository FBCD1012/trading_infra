# CSV Delivery Index Implementation Plan

> **For Claude:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task.

**Goal:** Eliminate repeated full CSV scans from settlement result delivery across all kernel lanes.

**Architecture:** Each adapter owns a lazy in-memory id index backed by the existing archive-aware CSV loader. Successful writes update the index; process restart reconstructs it from durable CSV sources.

**Tech Stack:** Rust, CSV append storage, SQLite settlement dispatcher, Cargo tests.

---

### Task 1: Add a lazy reusable delivery index

**Files:**
- Modify: `src/app/settlement_reconciliation.rs`

1. Write a failing test that loads an id, removes the source, and verifies later
   lookups still use cached state.
2. Add `CsvDeliveryIndex` with lazy `contains` and post-write `insert`.
3. Run the focused unit test.

### Task 2: Migrate every settlement adapter

**Files:**
- Modify: `src/app/microstructure_settlement.rs`
- Modify: `src/app/paper_settlement.rs`
- Modify: `src/app/alpha_context_settlement.rs`
- Modify: `src/app/ten_minute_pricing_settlement.rs`
- Modify: `src/app/poly_two_leg_settlement.rs`
- Modify: `src/app/cross_market_probability_settlement.rs`

1. Add one index field to each adapter.
2. Replace per-delivery full CSV loads with cached lookups.
3. Insert keys only after durable output succeeds.
4. Preserve shadow behavior and notifications.

### Task 3: Verify and ship

1. Run reconciliation and adapter-specific tests.
2. Run settlement integration tests.
3. Run `cargo fmt --check` and `cargo test`.
4. Build the release binary.
5. Restart only with explicit awareness that the current collection process must be
   replaced to load the new binary.
