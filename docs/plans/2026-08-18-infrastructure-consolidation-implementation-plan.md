# Persistence and Process-Lock Infrastructure Consolidation Implementation Plan

> **For Claude:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task.

**Goal:** Consolidate repeated atomic persistence, managed CSV, and process-lock implementations into `trading-infra`, preserving every external byte/schema/path and producing a net reduction in production source.

**Architecture:** Keep model identity and hashing in network-free `trading-core`; move filesystem mechanics to narrowly scoped `trading-infra` primitives. Migrate one vertical slice at a time, retain caller-specific error context and public compatibility routes during each slice, then delete local implementations and guard the ownership boundary with tests.

**Tech Stack:** Rust 2024, Cargo workspace, `anyhow`, `serde`/`serde_json`, Unix `flock`/PID liveness checks, existing integration and architecture tests.

---

## Frozen compatibility rules

- Do not change model inference, probability arithmetic, settlement timing, CLI output, artifact paths, schema versions, CSV columns, JSON field order, or historical readers.
- Preserve the existing JSON byte variants independently: compact, pretty, and pretty durable with the caller's current trailing-newline behavior.
- Preserve all three lock semantics as separate types: advisory OS lock, exclusive sentinel lock, and recoverable PID-owner lock.
- Only the recoverable PID lock may remove a stale lock file.
- Every task ends in a focused commit and may be reverted independently.
- Do not count moved tests, compressed formatting, removed comments, or generated code as source reduction.

### Task 1: Add the atomic-file infrastructure primitive

**Files:**

- Create: `crates/trading-infra/src/storage/atomic_file.rs`
- Modify: `crates/trading-infra/src/storage/mod.rs`
- Modify: `crates/trading-infra/src/storage/atomic_json.rs`

**Step 1: Write failing behavior tests**

Add unit tests in `atomic_file.rs` that require:

- replacement leaves the requested bytes at the target;
- reject-existing never overwrites an existing target;
- a failed write leaves the previous target intact and removes the operation's temporary file;
- text and byte entry points share the same replacement rules;
- durable and non-durable modes produce identical target bytes.

Extend `atomic_json.rs` tests to freeze compact, pretty, and pretty-durable serialized bytes, including whether a trailing newline is present.

**Step 2: Run the focused tests and confirm the new API is missing**

Run: `cargo test -p trading-infra storage::atomic_`

Expected: FAIL because `atomic_file` and its explicit write policy/durability API do not exist.

**Step 3: Implement the minimal primitive**

Implement same-directory unique temporary files, `Replace` and `RejectExisting` policies, optional file `sync_all`, rename/persist, and operation-owned temporary cleanup. Refactor `atomic_json` so serialization remains there but all filesystem mechanics delegate to `atomic_file`.

Do not add schema awareness, locking, or model-specific helpers.

**Step 4: Verify the crate**

Run: `cargo fmt --check`

Run: `cargo test -p trading-infra`

Expected: PASS.

**Step 5: Commit**

```bash
git add crates/trading-infra/src/storage
git commit -m "refactor: centralize atomic file writes"
```

### Task 2: Add explicit process-lock infrastructure types

**Files:**

- Create: `crates/trading-infra/src/process_lock.rs`
- Modify: `crates/trading-infra/src/lib.rs`
- Test: `crates/trading-infra/src/process_lock.rs`

**Step 1: Write failing lock-semantic tests**

Add tests that require:

- `AdvisoryFileLock` rejects a second writer and reopens after the first guard drops;
- `ExclusiveSentinelLock` uses create-new semantics, rejects contention, and removes only its owned sentinel on drop;
- `RecoverablePidLock` rejects a live owner, recovers a demonstrably dead PID, writes the current PID, and removes only a file still owned by the current guard;
- parent directories are created consistently;
- advisory and sentinel locks never invoke stale-owner recovery.

**Step 2: Run the focused tests and confirm failure**

Run: `cargo test -p trading-infra process_lock`

Expected: FAIL because the three infrastructure types do not exist.

**Step 3: Implement the three narrow types**

Move the existing Unix non-blocking `flock` behavior into `AdvisoryFileLock`. Implement create-new/drop cleanup in `ExclusiveSentinelLock`. Move PID parsing, liveness probing, bounded retry, owner verification, and stale recovery into `RecoverablePidLock`.

Accept caller-provided conflict context without emitting success output. Do not introduce a universal lock enum.

**Step 4: Verify**

Run: `cargo fmt --check`

Run: `cargo test -p trading-infra process_lock`

Expected: PASS.

**Step 5: Commit**

```bash
git add crates/trading-infra/src/lib.rs crates/trading-infra/src/process_lock.rs
git commit -m "refactor: centralize process lock primitives"
```

### Task 3: Migrate Path Risk as the first complete vertical slice

**Files:**

- Modify: `src/research/ten_minute_path_risk/future_oos.rs`
- Modify: `src/research/ten_minute_path_risk/future_oos/lifecycle.rs`
- Modify: `src/research/ten_minute_path_risk/future_oos/persistence.rs`
- Delete: `src/research/ten_minute_path_risk/future_oos/locking.rs`
- Modify: `tests/ten_minute_path_risk_future_oos.rs`
- Modify: `tests/architecture_boundaries.rs`

**Step 1: Add compatibility and ownership tests**

Freeze representative Path Risk state/report JSON bytes, CSV header/escaping/append order, live-lock conflict, dead-PID recovery, and CLI-visible error context. Add an architecture assertion that the Path Risk Future OOS tree contains no local `RuntimeLock`, atomic-write implementation, or CSV quoting/header implementation.

**Step 2: Run the vertical-slice tests and confirm the boundary test fails**

Run: `cargo test --test ten_minute_path_risk_future_oos`

Run: `cargo test --test architecture_boundaries path_risk_future_oos_uses_shared_persistence_and_locking`

Expected: compatibility tests PASS; new architecture test FAILS while local implementations remain.

**Step 3: Migrate with no protocol changes**

Replace Path Risk local atomic bytes/JSON, CSV setup/escaping, and `RuntimeLock` with `trading_infra` APIs. Preserve exact paths, headers, byte layout, durability, PID recovery, and error messages. Delete `locking.rs` and the persistence helpers that have become pure forwarding wrappers.

**Step 4: Verify the complete Path Risk family**

Run: `cargo test --test ten_minute_path_risk_future_oos --test ten_minute_path_risk_cli --test ten_minute_path_risk_artifact --test ten_minute_path_risk_dataset --test ten_minute_path_risk_model --test ten_minute_path_risk_training`

Run: `cargo test --test architecture_boundaries path_risk_future_oos_uses_shared_persistence_and_locking`

Expected: PASS with byte-for-byte fixtures unchanged.

**Step 5: Commit**

```bash
git add crates/trading-infra src/research/ten_minute_path_risk tests
git commit -m "refactor: migrate path risk persistence infrastructure"
```

### Task 4: Remove command and archive atomic-write duplication

**Files:**

- Modify: `src/archive/manifest.rs`
- Modify: `src/main/dispatch/crowd_entry_joint_path.rs`
- Modify: `src/main/dispatch/ten_minute/path_risk.rs`
- Modify: relevant existing archive and command integration tests
- Modify: `tests/architecture_boundaries.rs`

**Step 1: Freeze successful bytes and failure semantics**

Add or extend tests for archive manifest JSON/text/bytes, Crowd Entry joint-path artifact output, and Path Risk command artifact output. Cover replace versus reject-existing behavior and confirm a failed operation does not damage the old target.

**Step 2: Add a failing architecture guard**

Assert that these modules do not define local `write_json_atomic`, `write_text_atomic`, `write_bytes_atomic`, or equivalent temporary-file/rename helpers.

Run: `cargo test --test architecture_boundaries command_and_archive_writes_use_trading_infra`

Expected: FAIL while wrappers remain.

**Step 3: Replace wrappers with infrastructure calls**

Use `atomic_file`/`atomic_json` directly. Keep serialization options, newline behavior, overwrite policy, path context, and public command output unchanged. Delete helpers that only rename a temporary file.

**Step 4: Verify focused behavior**

Run the existing archive tests and the Crowd Entry joint-path/Path Risk command tests discovered by `cargo test -- --list` for those modules.

Run: `cargo test --test architecture_boundaries command_and_archive_writes_use_trading_infra`

Expected: PASS.

**Step 5: Commit**

```bash
git add src/archive src/main/dispatch tests/architecture_boundaries.rs
git commit -m "refactor: remove local atomic write wrappers"
```

### Task 5: Move managed CSV ownership into `trading-infra`

**Files:**

- Create: `crates/trading-infra/src/storage/managed_csv.rs`
- Modify: `crates/trading-infra/src/storage/mod.rs`
- Modify: `src/storage.rs`
- Modify: `src/storage/csv.rs`
- Delete: `src/storage/csv_writer.rs`
- Modify: App, Liquidity, Crowd Entry, and research imports only where compatibility re-export cannot preserve them
- Modify: `tests/architecture_boundaries.rs`

**Step 1: Move the current CSV tests to the future owner and add concurrency coverage**

Freeze:

- exact header creation;
- RFC-style comma, quote, and newline escaping;
- single and batch append order;
- `WriteIfMissing` behavior;
- dot-legacy and timestamped-legacy rotation names;
- no row interleaving when two threads append through the same canonical path.

**Step 2: Add a failing ownership test**

Change the architecture requirement from “owned by root storage” to “owned by `trading-infra`,” and reject production definitions of `CsvHeaderPolicy` or managed CSV append/header functions outside the infra file.

Run: `cargo test --test architecture_boundaries domain_modules_use_infra_managed_csv`

Expected: FAIL because `src/storage/csv_writer.rs` still owns the implementation.

**Step 3: Implement infra ownership with a temporary compatibility route**

Move the implementation and only the path-scoped writer-lock registry needed by it into `trading-infra`. Keep enum variants and function signatures stable. Re-export temporarily through `src/storage.rs` so the broad caller migration is mechanical and successful output is unchanged. Do not move unrelated storage health, maintenance, or SLO state.

**Step 4: Remove the root implementation**

Delete `src/storage/csv_writer.rs`. Reduce `src/storage/csv.rs` to a compatibility re-export only if root paths still require it; otherwise migrate imports and delete it too. Confirm no App, Liquidity, Crowd Entry, or research module depends on App-owned CSV code.

**Step 5: Verify storage consumers**

Run: `cargo test -p trading-infra storage::managed_csv`

Run: `cargo test --test architecture_boundaries`

Run focused App, Liquidity, Crowd Entry, and recorder tests that exercise CSV output.

Expected: PASS with unchanged headers and rows.

**Step 6: Commit**

```bash
git add crates/trading-infra/src/storage src/storage.rs src/storage src/app src/liquidity src/crowd_entry src/research tests/architecture_boundaries.rs
git commit -m "refactor: move managed csv into infrastructure"
```

### Task 6: Migrate all remaining OOS and research locks

**Files:**

- Modify: `src/research/ten_minute_m2/future_oos.rs`
- Modify: `src/research/ten_minute_m4/future_oos.rs`
- Modify: `src/research/ten_minute_m0_lead5m_oos.rs`
- Modify: `src/research/ten_minute_m0_lead5m_oos/lifecycle.rs`
- Modify: `src/research/ten_minute_m2/calibration_v3/future_support.rs`
- Modify: `src/research/ten_minute_m2/live_shadow.rs`
- Modify: `src/research/microstructure_freeze.rs`
- Modify: `src/research/cross_market_fusion_state.rs`
- Modify: `crates/trading-core/src/oos_kernel.rs`
- Modify: `src/research/oos_kernel.rs`
- Modify: `tests/shared_oos_kernel.rs`
- Modify: `tests/microstructure_freeze.rs`
- Modify: `tests/cross_market_fusion_state.rs`
- Modify: `tests/architecture_boundaries.rs`

**Step 1: Freeze each existing semantic mapping**

Map callers explicitly:

- M2 Future OOS, M4 Future OOS, M3 v3, and M2 live shadow use `ExclusiveSentinelLock`;
- Lead5m OOS uses `AdvisoryFileLock`;
- Path Risk already uses `RecoverablePidLock` from Task 3;
- Microstructure Freeze and Cross-Market Fusion retain their current age-based stale policy through a narrowly configured recoverable lock adapter only if tests prove semantic equivalence. If their state files do not contain a verifiable PID owner, do not silently convert age to PID liveness; add an explicit age-owned lock primitive or keep the local policy until a separately approved migration.

Add conflict, reopen-after-drop, stale, and owner-preservation tests before changing implementations.

**Step 2: Add a failing architecture guard**

Reject local lock structs and filesystem lock mechanics in the listed research trees, and require filesystem locks to come from `trading-infra`, not `trading-core`.

Run: `cargo test --test architecture_boundaries research_process_locks_are_owned_by_infra`

Expected: FAIL while lock implementations remain in core/research.

**Step 3: Migrate the unambiguous callers first**

Replace M2/M3/M4/Lead5m local/core lock types with the matching infra types. Preserve all caller conflict strings. Once no caller imports them, remove `ExclusiveUpdateLock` and `AdvisoryUpdateLock` plus their filesystem dependencies from `trading-core`; retain SHA/serialization identity helpers there.

**Step 4: Migrate or explicitly defer age-based locks**

Use the tests to decide whether Microstructure Freeze and Cross-Market Fusion can share one exact age-based sentinel implementation. If yes, place that fourth explicit primitive in infra and delete both locals. If not, document the incompatibility and leave them unchanged rather than weakening ownership safety. The task may complete with this bounded deferral, but the architecture assertion must name the allowed files precisely.

**Step 5: Verify all lock consumers**

Run: `cargo test --test shared_oos_kernel --test ten_minute_m2_future_oos --test ten_minute_m4_future_oos --test ten_minute_m0_lead5m_oos --test microstructure_freeze --test cross_market_fusion_state`

Run: `cargo test --test architecture_boundaries research_process_locks_are_owned_by_infra`

Expected: PASS.

**Step 6: Commit**

```bash
git add crates/trading-core crates/trading-infra src/research tests
git commit -m "refactor: consolidate research process locks"
```

### Task 7: Remove compatibility wrappers and measure the phase

**Files:**

- Modify or delete: `src/storage/csv.rs`
- Modify: `src/storage.rs`
- Modify: `tests/architecture_boundaries.rs`
- Create: `docs/refactor/2026-08-18-infrastructure-consolidation-report.md`

**Step 1: Find remaining duplicate mechanics**

Run:

```bash
rg -n "create_new\(true\)|NamedTemp|temp.*rename|fn write_.*atomic|struct .*Lock|fn append_csv|fn initialize_csv|fn prepare_csv_header" src crates
```

Classify every result as infrastructure ownership, caller protocol logic, or an explicitly documented exception. Do not delete business-specific code merely to satisfy the search.

**Step 2: Remove forwarding that no longer protects compatibility**

Migrate remaining internal imports to `trading_infra`, then delete root CSV/atomic/lock wrappers that have no external or test responsibility. Tighten architecture tests to prevent recurrence.

**Step 3: Run full verification**

Run: `cargo fmt --check`

Run: `cargo check --workspace --all-targets`

Run: `cargo test --workspace --all-targets`

Run: `bash scripts/test_start_scripts.sh` if present; otherwise run every existing start-script/process-cleanup test target reported by the repository.

Run: `git diff --check`

Expected: all PASS.

**Step 4: Measure rather than estimate**

Record before/after production Rust/shell line counts, root package dependency reachability, oversized-module count, release binary size, and build/test duration using the same commands as the frozen refactor baseline. Report:

- gross added infrastructure lines;
- deleted duplicate production lines;
- net phase reduction;
- any precise deferred exceptions;
- confirmation that model/schema/CLI golden tests stayed identical.

The phase fails its completion gate if production source grows or if only wrappers moved without deleting their former implementations.

**Step 5: Commit**

```bash
git add crates src tests docs/refactor
git commit -m "docs: verify infrastructure consolidation"
```

## Phase exit criteria

- All targeted persistence and lock mechanics have one documented owner or one narrow, justified exception.
- Root/runtime/research code retains protocol decisions but not generic filesystem mechanics.
- Production source count is lower than at phase start.
- M2, M3, M4, Path Risk, Crowd Entry, Archive, App, and Liquidity golden behavior is unchanged.
- `cargo check --workspace --all-targets` and `cargo test --workspace --all-targets` pass.
- Every implementation task is independently committed and reversible.
