# Runtime Module Split And Legacy Archive Implementation Plan

> **For Claude:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task.

**Goal:** Split the largest active runtime collectors into focused modules and safely archive inactive legacy/v2 data without changing runtime behavior.

**Architecture:** Preserve the current public module paths and move private implementation groups into child modules with `pub(super)` or `pub(crate)` visibility only where required. Treat existing tests and serialized schemas as compatibility locks. Archive only an explicit inventory after active-path and modification-time checks.

**Tech Stack:** Rust 2024, Tokio, serde, CSV/JSONL, tar/gzip, SHA-256, Cargo test suite.

---

### Task 1: Lock Current Behavior

**Files:**
- Test: `src/app/polymarket_probability.rs`
- Test: `src/app/tests/microstructure_samples.rs`

1. Run the existing focused Polymarket and microstructure tests before moving code.
2. Record current public types and CSV headers used outside each module.
3. Confirm the working tree contains no generated source changes from test execution.

### Task 2: Split Polymarket Models And Discovery

**Files:**
- Create: `src/app/polymarket_probability/models.rs`
- Create: `src/app/polymarket_probability/discovery.rs`
- Modify: `src/app/polymarket_probability.rs`

1. Add compile-time module visibility tests by moving the existing parser/discovery tests first.
2. Move Gamma response types, quote/tape types, slug discovery, target parsing, and asset normalization.
3. Re-export only the types required by the parent collector and research-context consumers.
4. Run focused parser/discovery and app library tests.

### Task 3: Split Polymarket REST And Persistence

**Files:**
- Create: `src/app/polymarket_probability/rest.rs`
- Create: `src/app/polymarket_probability/persistence.rs`
- Create: `src/app/polymarket_probability/tests.rs`
- Modify: `src/app/polymarket_probability.rs`

1. Move existing REST scheduler tests before implementation movement.
2. Move scheduler, priority, batching, midpoint parsing, and error classification into `rest`.
3. Move tape serialization and atomic snapshot/registry writes into `persistence`.
4. Move remaining embedded tests to `tests.rs`.
5. Keep collector orchestration and public entry point in the parent.
6. Run all Polymarket unit and integration tests.

### Task 4: Split Microstructure Models And Persistence

**Files:**
- Create: `src/app/microstructure_samples/models.rs`
- Create: `src/app/microstructure_samples/csv.rs`
- Create: `src/app/microstructure_samples/pending.rs`
- Modify: `src/app/microstructure_samples.rs`

1. Run existing collector, duplicate-event, settlement, restart, and schema tests.
2. Move row/pending structures and conversion implementations into `models`.
3. Move both CSV serializers into `csv` without changing headers or field order.
4. Move pending restore/checkpoint helpers into `pending`.
5. Keep observation, event selection, settlement orchestration, and storage scheduling in the parent.
6. Run focused microstructure tests.

### Task 5: Archive Inactive Legacy/V2 Data

**Files:**
- Create: `artifacts/schema_archives/<run>_legacy_v2.manifest.txt`
- Create: `artifacts/schema_archives/<run>_legacy_v2.tar.gz`
- Create: `artifacts/schema_archives/<run>_legacy_v2.sha256`

1. Build an explicit inventory from legacy/v2 filenames under `logs/`.
2. Exclude every path referenced by current config and every v3/Poly/current output.
3. Record size, modification time, and SHA-256 before archive creation.
4. Create the archive without following symlinks.
5. Verify archive listing, archive checksum, and each extracted member checksum in a temporary directory.
6. Recheck source size and modification time; only then delete archived source files.
7. Report reclaimed uncompressed bytes and retained archive size.

### Task 6: Full Verification

**Files:**
- No production changes expected.

1. Run `cargo fmt --all -- --check`.
2. Run `cargo test --quiet`.
3. Run `cargo clippy --quiet --all-targets` and separate pre-existing warnings from new warnings.
4. Run `git diff --check`.
5. Confirm active configured files still exist and are not present in the legacy archive.
6. Confirm strategy configuration and serialized headers have no semantic diff.
