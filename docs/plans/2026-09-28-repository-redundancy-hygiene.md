# Repository Redundancy Hygiene Implementation Plan

> **For Claude:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task.

**Goal:** Bound legacy text-log growth, produce a deterministic duplicate-artifact audit, archive completed plans, and perform only verified recoverable cleanup without touching active market or research data.

**Architecture:** Shell helpers own launcher-local file hygiene because they run before child processes and must not enter the Rust market hot path. A dedicated integration-test target executes the helpers in temporary directories. One-time cleanup is performed only after repository verification and re-checks live-process, Git merge, and worktree cleanliness gates immediately before mutation.

**Tech Stack:** Bash 3-compatible scripts, gzip, SHA-256 (`shasum` with `sha256sum` fallback), Rust integration tests, Git worktrees.

---

### Task 1: Bound the legacy Liquidity launcher log

**Files:**
- Create: `scripts/lib/bounded_log.sh`
- Modify: `scripts/start_ten_minute_joint_live.sh`
- Create: `tests/repository_hygiene_scripts.rs`

**Step 1: Write the failing tests**

Add tests that source `bounded_log.sh` and verify:

- a missing file and a file below the threshold are untouched;
- a file at the threshold becomes `.1.gz` and gzip round-trips the exact bytes;
- repeated rotations keep newest-first numbering and delete only the archive beyond the configured retention;
- a path containing spaces works;
- invalid thresholds, symlinks, and directories fail without changing their targets.

Add an architecture assertion that `start_ten_minute_joint_live.sh` sources the helper and rotates only inside the owned-Liquidity start branch, before the output redirection.

**Step 2: Run the tests and verify RED**

Run:

```bash
cargo test --test repository_hygiene_scripts -- --nocapture
```

Expected: failure because `scripts/lib/bounded_log.sh` does not exist.

**Step 3: Implement the minimal helper**

Implement `rotate_bounded_log PATH MAX_BYTES RETENTION` with these rules:

- accept only positive integer limits;
- no-op for a missing regular file or a file smaller than `MAX_BYTES`;
- reject symlinks and non-regular paths;
- acquire an adjacent atomic directory lock;
- rename the closed active file to a private staging name;
- gzip to a temporary file and verify with `gzip -t` before changing archives;
- shift verified `.N.gz` archives from high to low, publish `.1.gz`, then remove staging;
- on compression failure, restore the original active path and return non-zero.

Source the helper near the other launcher libraries. In `start_liquidity`, call it immediately before launching a newly owned Liquidity service using:

```text
LIQUIDITY_TEXT_LOG_MAX_BYTES (default 134217728)
LIQUIDITY_TEXT_LOG_RETENTION (default 4)
```

Do not rotate when `health_ready` causes the launcher to reuse an existing process.

**Step 4: Run tests and shell validation**

Run:

```bash
cargo test --test repository_hygiene_scripts -- --nocapture
bash -n scripts/lib/bounded_log.sh
bash -n scripts/start_ten_minute_joint_live.sh
```

Expected: all pass.

**Step 5: Commit**

```bash
git add scripts/lib/bounded_log.sh scripts/start_ten_minute_joint_live.sh tests/repository_hygiene_scripts.rs
git commit -m "infra: bound legacy launcher logs"
```

### Task 2: Add a read-only duplicate artifact audit

**Files:**
- Create: `scripts/audit_artifact_duplicates.sh`
- Modify: `tests/repository_hygiene_scripts.rs`

**Step 1: Write the failing tests**

Add fixtures with:

- two equal-size files with different contents;
- three byte-identical files in different directories;
- a smaller file below the minimum size;
- files under `market_tape_v1`, `runtime_resets`, `archived_worktrees`, and `data_quality`;
- filenames containing spaces.

Assert that the default audit:

- hashes by contents rather than size alone;
- emits one canonical path and one row per duplicate;
- produces stable lexical ordering and exact reclaimable-byte totals;
- excludes active/recovery roots by default;
- includes them only with `--include-active`;
- rewrites the output atomically and never changes fixture bytes.

**Step 2: Run the tests and verify RED**

Run:

```bash
cargo test --test repository_hygiene_scripts duplicate -- --nocapture
```

Expected: failure because the audit script does not exist.

**Step 3: Implement the minimal audit script**

Implement a Bash 3-compatible command with required `--root` and `--output`, optional `--min-bytes`, and explicit `--include-active`. Resolve both paths, reject an output inside a scanned source file position, use NUL-delimited traversal, hash qualifying files, sort by `(size, sha256, path)`, and atomically publish a TSV with:

```text
sha256 size_bytes canonical_path duplicate_path reclaimable_bytes
```

The command is read-only with respect to the scan root.

**Step 4: Run tests and syntax validation**

Run:

```bash
cargo test --test repository_hygiene_scripts -- --nocapture
bash -n scripts/audit_artifact_duplicates.sh
```

Expected: all pass.

**Step 5: Commit**

```bash
git add scripts/audit_artifact_duplicates.sh tests/repository_hygiene_scripts.rs
git commit -m "infra: audit duplicate research artifacts"
```

### Task 3: Archive completed plans without losing history

**Files:**
- Create: `docs/archive/plans/README.md`
- Create: `docs/archive/plans/2026-09/README.md`
- Move: completed `docs/plans/2026-09-{15..22}-*.md` files to `docs/archive/plans/2026-09/`
- Modify: references discovered by `rg` that point to moved paths

**Step 1: Inventory references**

Run a sorted inventory and `rg` for every candidate path. Exclude any plan that is referenced as a current operating instruction or is not paired with completed implementation evidence.

**Step 2: Move the verified completed plans**

Use `git mv` so history remains visible. The archive index must state that archived plans are historical evidence and that current behavior is defined by source, current architecture docs, and operations docs.

**Step 3: Verify links and repository policy**

Run:

```bash
rg -n 'docs/plans/2026-09-(15|16|17|18|19|20|21|22)-' README.md docs scripts crates tests
cargo test --test architecture_boundaries
```

Expected: no stale path references and architecture tests pass.

**Step 4: Commit**

```bash
git add docs
git commit -m "docs: archive completed September plans"
```

### Task 4: Verify code changes before operational cleanup

**Files:** none

**Step 1: Run focused tests**

```bash
cargo test --test repository_hygiene_scripts -- --nocapture
cargo test --test start_services_script
cargo test --test architecture_boundaries
```

Expected: all pass.

**Step 2: Run formatting and workspace checks**

```bash
cargo fmt --all -- --check
cargo check --workspace --all-targets
cargo test --workspace
```

Expected: all commands exit zero.

### Task 5: Perform gated one-time cleanup

**Files:**
- Create outside Git tracking: `artifacts/data_quality/artifact_duplicate_audit_20260928.tsv`

**Step 1: Generate the duplicate manifest**

Run the audit against `artifacts/` with a 50 MiB minimum. Confirm the report contains only exact-content duplicate groups and does not include active/recovery roots.

**Step 2: Retire only the verified clean merged worktree**

Re-check `codex/shock-quality-view-v1` is clean, fully merged into `main`, and unused by a live process. Remove that checkout with Git worktree machinery and delete only the merged local branch. Do not touch `codex/compute-tail-diagnostics` or any unmerged branch.

**Step 3: Gate build-cache cleanup on process ownership**

Inspect live commands for `/Users/dongqing/trading_system/target/`. If any live process uses that tree, report cleanup as deferred. Otherwise run `cargo clean` in the main checkout and record the reclaimed bytes.

**Step 4: Confirm protected data is unchanged**

Compare pre/post path, size, modification time, and SHA-256 samples for active Raw Tape, active depth/aggTrade/behavior files, settlement databases, model artifacts, and the untracked data-quality notebook. Confirm no protected path changed because of cleanup.

### Task 6: Commit final documentation and report

**Files:**
- Modify: `docs/plans/2026-09-28-repository-redundancy-hygiene.md` only if actual verification requires a recorded deviation

**Step 1: Inspect the complete diff**

```bash
git status --short
git diff --check
git log --oneline --decorate -5
```

**Step 2: Record any verified deviation**

If build-cache cleanup is deferred due to a live process, document that fact rather than stopping or modifying the process.

**Step 3: Commit only if documentation changed**

```bash
git add docs/plans/2026-09-28-repository-redundancy-hygiene.md
git commit -m "docs: record redundancy hygiene verification"
```

## Execution record

- Verification completed on 2026-09-28: focused script and architecture tests,
  formatting, all-target workspace checking, and the complete workspace test suite
  exited successfully.
- The exact-content artifact audit found 7 duplicate paths representing
  1,023,697,025 reclaimable bytes. The audit remained read-only; no research
  artifact was removed.
- `codex/shock-quality-view-v1` was re-checked as clean, fully merged, and unused
  by live processes before its worktree and local branch were removed.
- Main-checkout build-cache cleanup was deliberately deferred because active
  market-data and OOS processes were executing binaries from
  `/Users/dongqing/trading_system/target/release`. Those processes were not
  stopped or modified.
- The completed isolation worktree had no live process ownership, so its
  rebuildable Rust cache was cleaned after verification (`cargo clean` reported
  11.4 GiB removed).
