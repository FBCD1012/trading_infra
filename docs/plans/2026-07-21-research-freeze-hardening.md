# Research And Freeze Hardening Implementation Plan

> **For Claude:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task.

**Goal:** Make forward discovery and frozen validation complete, version-safe, statistically correct, concurrency-safe, and non-blocking during long-running research.

**Architecture:** Add an archive-aware bounded markout reader that produces an explicit coverage manifest, then make freeze updates consume only complete windows. Extend frozen state with versioned signatures and block-level evidence, and isolate it operationally from discovery. Reuse the existing storage worker for rotation and reduce pending-markout checkpoint frequency.

**Tech Stack:** Rust, Tokio, Serde, gzip archives, CSV streaming, deterministic block bootstrap, Bash watcher scripts.

---

### Task 1: Archive-Aware Forward Window Input

**Files:**
- Modify: `src/research/microstructure_edge.rs`
- Modify: `src/main.rs`
- Test: `tests/microstructure_research.rs`

**Steps:**

1. Add failing tests that write one active CSV and one numbered `.gz` archive, then request a window spanning both files.
2. Verify the current single-file loader misses archived rows.
3. Add `WindowedMarkoutLoad` and `WindowCoverageManifest`.
4. Discover active and numbered archives, stream each source, filter by requested time before retaining records, and deduplicate by observation/sample identity.
5. Require source coverage at both window boundaries; return diagnostics for incomplete windows.
6. Make forward Edge and freeze CLI paths use the bounded archive-aware reader.
7. Verify focused research tests.

### Task 2: Versioned Frozen Evidence And Correct Bootstrap

**Files:**
- Modify: `src/config.rs`
- Modify: `config.yaml`
- Modify: `src/research/microstructure_edge.rs`
- Modify: `src/research/microstructure_freeze.rs`
- Test: `tests/microstructure_freeze.rs`

**Steps:**

1. Add failing tests proving feature-version changes create different hashes.
2. Add failing tests proving nomination ranks by confidence/edge rather than hash order.
3. Add failing tests proving rejected candidates free active slots.
4. Add failing tests proving aggregate block evidence can pass despite one weak window.
5. Bind schema version, feature version, and cluster gap to `CandidateSignature`.
6. Carry 10-minute condition/edge block summaries in `FreezeWindowMetric` and aggregate state.
7. Recompute deterministic aggregate bootstrap lower/upper confidence bounds.
8. Add configurable rejection thresholds and active-status accounting.
9. Sort nominations deterministically by evidence strength.
10. Verify freeze tests and config tests.

### Task 3: State Integrity And Pipeline Fault Isolation

**Files:**
- Modify: `src/research/microstructure_freeze.rs`
- Modify: `src/main.rs`
- Modify: `scripts/watch_microstructure_edge.sh`
- Modify: `tests/microstructure_freeze.rs`
- Modify: `tests/start_services_script.rs`

**Steps:**

1. Add a failing test for reused window ID with changed boundaries.
2. Add a failing script test requiring freeze errors to be handled without watcher exit.
3. Store processed window boundaries, not only IDs.
4. Add an exclusive lock around freeze load/apply/persist.
5. Emit compact frozen reports without embedding the entire cumulative state.
6. Catch freeze and compression failures in the watcher, record a diagnostic, and continue scheduling discovery.
7. Verify duplicate-window idempotence and Bash syntax.

### Task 4: Fail-Closed Config Loading

**Files:**
- Modify: `src/main.rs`
- Test: `src/main.rs`

**Steps:**

1. Add a failing CLI/runtime helper test showing a missing or malformed explicit config is rejected.
2. Replace runtime/research `Config::load(...).unwrap_or_default()` calls with contextual errors.
3. Keep `Config::default()` only for tests and explicit default construction.
4. Verify all CLI parser and config tests.

### Task 5: Remove Storage Work From The Sampling Hot Path

**Files:**
- Modify: `src/app/microstructure_samples.rs`
- Modify: `src/app/bootstrap.rs`
- Modify: `src/app.rs`
- Modify: `src/storage.rs`
- Test: `src/app/tests/microstructure_samples.rs`

**Steps:**

1. Add a failing test proving sample observation enqueues rotation without invoking synchronous gzip.
2. Add a failing test proving repeated snapshots do not rewrite pending state before the checkpoint interval.
3. Inject or create `StorageMaintenance` for microstructure sample/state and markout files.
4. Replace synchronous rotation with bounded enqueue calls.
5. Add dirty/checkpoint timestamps for pending markouts; force checkpoint after settlement batches and keep restart restoration.
6. Record queue/checkpoint failures in the existing storage SLO.
7. Verify microstructure sample persistence and rotation tests.

### Task 6: Verification

**Files:**
- No production changes expected.

**Steps:**

1. Run `cargo fmt --all -- --check`.
2. Run focused research, freeze, storage, config, and script tests.
3. Run `cargo test --quiet`.
4. Run `cargo clippy --all-targets`; report remaining pre-existing warnings separately.
5. Run a temporary real-CSV window spanning active/archived inputs.
6. Confirm Paper and Live configuration are unchanged by freeze updates.
