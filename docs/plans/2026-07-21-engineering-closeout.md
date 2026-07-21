# Engineering Closeout Implementation Plan

> **For Claude:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task.

**Goal:** Complete the final low-risk storage-boundary and test-layout refactor without changing trading or research behavior.

**Architecture:** Generic serialization utilities live under `storage`; app and research modules retain schema ownership and call those helpers. Large inline test modules move into adjacent files while remaining nested under their production module.

**Tech Stack:** Rust, serde, anyhow, Cargo test/Clippy/fmt.

---

### Task 1: Neutral CSV Codec

**Files:**
- Create: `src/storage/csv.rs`
- Modify: `src/storage.rs`
- Modify: `src/app/csv_writer.rs`
- Modify: `src/app/cross_market_probability.rs`
- Modify: `src/research/cross_market_probability.rs`

1. Add failing unit tests for CSV escaping and quoted-field parsing under `storage::csv`.
2. Run the focused tests and confirm the module/API is missing.
3. Move the generic codec implementation into `storage::csv`.
4. Update app and research imports without changing row output.
5. Run focused CSV and cross-market tests.

### Task 2: Atomic JSON Persistence

**Files:**
- Create: `src/storage/atomic_json.rs`
- Modify: `src/storage.rs`
- Modify duplicated persistence call sites under `src/app` and `src/research`.

1. Add failing tests for compact writes, pretty writes, replacement, and parent creation.
2. Run the focused tests and confirm the API is missing.
3. Implement same-directory temporary write plus atomic rename with contextual errors.
4. Migrate only call sites already using temporary write plus rename.
5. Run focused persistence tests.

### Task 3: Extract Large Inline Tests

**Files:**
- Create: `src/app/polymarket_context/tests.rs`
- Create: `src/state/classifier/tests.rs`
- Create: `src/liquidity/engine/tests.rs`
- Modify: `src/app/polymarket_context.rs`
- Modify: `src/state/classifier.rs`
- Modify: `src/liquidity/engine/mod.rs`

1. Record the existing test names and run focused baseline tests.
2. Move each inline test body into an adjacent external nested module.
3. Re-run the same focused tests and confirm names/counts are preserved.

### Task 4: Full Verification

1. Run `cargo fmt --check`.
2. Run `cargo clippy --all-targets`.
3. Run `cargo test`.
4. Run `git diff --check` and inspect the scoped diff.
5. Confirm no strategy/config/schema changes are present in the closeout diff.
