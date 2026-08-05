# Rust Engine Generation Archive Implementation Plan

**Goal:** Replace the engine-generation Python archiver with a modular native Rust
workflow and retain one-command verified archive plus optional fresh startup.

**Architecture:** A library-owned archive subsystem consumes the existing typed
configuration, freezes an explicit inventory, moves files transactionally, writes
compatible manifests, creates and reopens a native tar/gzip bundle, and verifies
all hashes before publishing success. The CLI remains a thin adapter.

---

### Task 1: Add archive domain tests and module skeleton

**Files:**
- Create: `src/archive/mod.rs`
- Create: `src/archive/inventory.rs`
- Create: `src/archive/manifest.rs`
- Create: `src/archive/safety.rs`
- Create: `src/archive/transaction.rs`
- Create: `src/archive/bundle.rs`
- Modify: `src/lib.rs`
- Modify: `Cargo.toml`

Write failing tests for path safety, inventory expansion, snapshot hashes,
transaction rollback, SQLite integrity, and tar verification. Add only the public
types needed to make the intended API compile.

### Task 2: Implement inventory and preflight

Load `Config` through the existing Rust parser. Map every current generation path
explicitly, expand report templates and managed rotations, add database/pending
companions, canonicalize safely, and reject symlinks, directories, paths outside
the repository, and archive overlap.

Implement writer detection and SQLite `quick_check`. Run focused tests.

### Task 3: Implement transactional archive and native bundle

Implement the move journal, conflict-safe reverse rollback, atomic JSON/text
writes, gzip-compressed tar creation, exact-member verification, per-member
size/hash verification, and final tar checksum publication.

Inject test-only failure points and prove both move and bundle failures restore
the original active files.

### Task 4: Add CLI and startup gating

**Files:**
- Modify: `src/main/cli.rs`
- Modify: `src/main/dispatch.rs`
- Modify: `src/main/tests.rs`

Add `archive-generation plan`, `run`, and `verify`. Add `--start-after` only to
`run`; execute the existing all-strategy launcher only after a verified result.
Test parsing and the no-start-on-failure boundary.

### Task 5: Remove replaced Python and update active documentation

**Files:**
- Delete: `scripts/archive_fresh_research.py`
- Delete: `scripts/tests/test_archive_fresh_research.py`
- Modify: `README.md`
- Modify: current 2026-07-30 operational plan references as required

Do not remove unrelated Python utilities.

### Task 6: Verify

Run:

```text
cargo test archive
cargo test
cargo fmt --check
bash -n scripts/*.sh scripts/lib/*.sh
target/debug/trading_system archive-generation plan --run-id verification
```

Confirm the plan performs no writes, an empty generation is reported cleanly, no
project writer remains, and the only removed Python files are the two replaced
archive files.
