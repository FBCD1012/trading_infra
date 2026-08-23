# Large File Deduplication Implementation Plan

> **For Claude:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task.

**Goal:** Complete M6-A by reducing five large production files below 800 lines while removing genuinely duplicated production code whenever an equivalent shared implementation exists.

**Architecture:** Split files only along ownership boundaries, then migrate repeated persistence, parsing, lifecycle, and display behavior into existing core/infra/runtime/research shared facilities. Preserve all external protocols and model behavior, and accept the milestone only after focused and workspace-wide regression tests pass.

**Tech Stack:** Rust workspace, Cargo, rusqlite, serde, CSV/JSON persistence, architecture integration tests.

---

### Task 1: Lock the net-reduction gate

**Files:**
- Modify: `tests/architecture_boundaries.rs`
- Modify: `docs/refactor/2026-08-17-milestones.md`

1. Extend the M6-A architecture test to check every new production module is at most 800 lines.
2. Record the M6-A production-line baseline and report net change without making a numerical reduction mandatory.
3. Run `cargo test --test architecture_boundaries m6a_` and confirm it fails while three targets remain oversized.

### Task 2: Consolidate Polymarket context responsibilities

**Files:**
- Modify: `crates/trading-runtime/src/app/polymarket_context.rs`
- Create: focused modules below `crates/trading-runtime/src/app/polymarket_context/`
- Test: relevant Polymarket and runtime integration tests

1. Characterize existing direction selection, sampling lifecycle, feature assembly, and displayed output with tests.
2. Extract ordinary child modules with explicit imports and visibility.
3. Reuse existing runtime time/status helpers where semantics and output are identical.
4. Delete replaced local helpers.
5. Run focused tests and verify every resulting production file is at most 800 lines.

### Task 3: Consolidate depth archive persistence

**Files:**
- Modify: `crates/trading-infra/src/depth_compact_archive.rs`
- Create: focused modules below `crates/trading-infra/src/depth_compact_archive/`
- Modify: existing shared storage/directory-publish modules only when two callers can use the API
- Test: `tests/depth_compact_archive.rs`, `tests/directory_publish.rs`

1. Lock archive byte/schema behavior with existing and focused tests.
2. Separate aggregation, partition publication, verification reads, and retention recovery.
3. Replace duplicate atomic-write and directory-publication code with infra shared implementations.
4. Delete replaced implementations and run focused tests.

### Task 4: Consolidate liquidity display rendering

**Files:**
- Modify: `crates/trading-runtime/src/liquidity_display.rs`
- Create: focused modules below `crates/trading-runtime/src/liquidity_display/`
- Modify: runtime display support only for identical cross-screen semantics
- Test: runtime/display snapshot and integration tests

1. Lock existing terminal text and ordering.
2. Split overview, book, trade/liquidation, and structure sections.
3. Share missing-value, health-state, timestamp, and numeric rendering where output is byte-identical.
4. Delete duplicate local formatters and run focused tests.

### Task 5: Revisit the first two targets for real reduction

**Files:**
- Modify: `crates/trading-research/src/microstructure_edge/`
- Modify: `crates/trading-infra/src/settlement/store/`
- Modify: existing shared CSV/time/storage helpers where justified

1. Compare moved input parsing and store operations with existing shared facilities.
2. Migrate only exact semantic matches.
3. Delete redundant adapters and local helpers.
4. Re-run microstructure and Settlement suites.

### Task 6: Verify and create the M6-A milestone

1. Run `cargo fmt --check`.
2. Run `cargo check --workspace --all-targets`.
3. Run `cargo test --workspace --all-targets -- --skip foreground_command_isolated_registers_once_and_exits_on_first_sigint`.
4. Generate production line-count and oversized-file reports.
5. Confirm external schemas, golden predictions, CLI text, and runtime dependency boundaries are unchanged.
6. Update the milestone board with final measured values and create one rollback-safe M6-A commit.
