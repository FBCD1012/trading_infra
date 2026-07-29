# Fresh All-Research Archive Implementation Plan

> **For Claude:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task.

**Goal:** Add one command that moves the prior formal research generation into a verified recoverable archive and then starts every research pipeline with new active files.

**Architecture:** A Python standard-library archiver resolves an explicit config-aware allowlist, freezes a concrete inventory, atomically moves files while retaining their repository-relative paths, writes hashes/manifests, creates and verifies a tarball, and rolls moves back on failure. A thin Bash wrapper refuses unsafe execution through the archiver, then `exec`s the existing all-strategy research owner only after verification.

**Tech Stack:** Python 3 standard library, Bash 3.2, SHA-256, tar/gzip, JSON manifests, Rust launcher integration tests.

---

### Task 1: Specify the research-generation inventory

**Files:**
- Create: `scripts/tests/test_archive_fresh_research.py`
- Create: `scripts/archive_fresh_research.py`

**Step 1: Write a failing config inventory test**

Build a temporary repository with a minimal `config.yaml` and representative
files for:

- all six settlement lanes;
- settlement SQLite plus `-wal` and `-shm`;
- Alpha context/paper and microstructure pending companions;
- ten-minute and Poly model/state files;
- managed CSV rotations;
- configured candidate and research reports.

Call the desired `build_inventory(root, config_path, archive_root)` API and
assert every formal research file appears exactly once.

**Step 2: Add exclusion assertions**

Create raw Polymarket tape, resolved assets, latest quotes, decisions, liquidity
readiness, replay, SLO, and an unrelated file. Assert none enters the inventory.

**Step 3: Run the tests and verify red**

Run:

```bash
python3 scripts/tests/test_archive_fresh_research.py
```

Expected: FAIL because the archiver module and inventory API do not exist.

### Task 2: Implement explicit config-aware inventory resolution

**Files:**
- Create: `scripts/archive_fresh_research.py`
- Test: `scripts/tests/test_archive_fresh_research.py`

**Step 1: Implement a narrow YAML scalar reader**

Read indentation and mapping keys only; do not implement general YAML. Resolve
only documented dotted keys with safe project defaults. Strip comments and
quotes, and reject non-scalar values for path fields.

**Step 2: Declare the formal-generation allowlist**

Include configured paths/defaults for:

- settlement database;
- ten-minute sample/markout/pending, model, candidate state and reports;
- Poly two-leg sample/markout/pending, Markov/fusion models and governance state;
- XPA signal/pending;
- Alpha context markout/pending;
- Alpha paper settlement/pending;
- microstructure formal samples/markouts/pending, freeze state and reports;
- other configured formal research reports and forward state;
- Polymarket research-context join and Alpha event-liquidity research outputs.

Do not include raw feed tapes or operational audit paths.

**Step 3: Freeze concrete companions**

For an explicit CSV path, discover only concrete managed rotations matching the
escaped filename plus `.N` or `.N.gz`. Derive only known `.pending.json`
companions. Convert report-template placeholders to a scoped concrete file
inventory before any move.

**Step 4: Enforce path safety**

Reject symlinks, directories, paths outside the repository, paths within the
archive destination, and duplicates after canonicalization.

**Step 5: Verify green**

Run the Python test. Expected: inventory and exclusion tests pass.

### Task 3: Specify move-only archive integrity and rollback

**Files:**
- Modify: `scripts/tests/test_archive_fresh_research.py`
- Modify: `scripts/archive_fresh_research.py`

**Step 1: Add a failing successful-archive test**

Call the desired `archive_generation(...)` API in a temporary repository.
Assert:

- active sources no longer exist;
- byte-identical originals exist below `<run>/files/<relative path>`;
- `manifest.json` records source, size, mtime and SHA-256;
- `archive-event.json` identifies the generation and config hash;
- `research-generation.tar.gz` and `.sha256` exist;
- reopening the tar and hashing members verifies every manifest record;
- the uncompressed moved originals remain present after verification.

**Step 2: Add a failing rollback test**

Inject a failure after at least one move. Assert every source is restored with
its original bytes, no active source is lost, and no success event is emitted.

**Step 3: Add plan-only test**

Assert `plan_generation(...)` reports the same frozen inventory but creates no
archive directory and moves no files.

**Step 4: Run and verify red**

Expected: FAIL because archive transaction and rollback do not exist.

### Task 4: Implement verified move-only archive transaction

**Files:**
- Modify: `scripts/archive_fresh_research.py`
- Test: `scripts/tests/test_archive_fresh_research.py`

**Step 1: Snapshot source metadata**

Hash each source before moving and record byte size and nanosecond mtime.

**Step 2: Move sources while preserving relative paths**

Use exact `Path.replace` operations into `<run>/files`. Keep an ordered move
journal for rollback. Never unlink or truncate a source.

**Step 3: Write manifests atomically**

Write temporary JSON files, flush and `fsync`, then replace them into the run
directory.

**Step 4: Create and verify the tarball**

Add moved files and manifests under stable relative member names. Reopen the
tarball, require the exact expected members, stream-hash every file member, and
compare it to the pre-move manifest. Write the tarball SHA-256 only after full
verification.

**Step 5: Roll back on any exception**

Reverse the move journal. Refuse rollback over a newly-created active path and
surface the exact conflict instead of overwriting it.

**Step 6: Verify green**

Run the Python archive tests. Expected: success, rollback and plan-only pass.

### Task 5: Specify process safety and the one-command launcher

**Files:**
- Modify: `scripts/tests/test_archive_fresh_research.py`
- Modify: `tests/start_services_script.rs`
- Create: `scripts/start_fresh_all_research.sh`

**Step 1: Add a failing process-safety test**

Inject a detected project PID into the Python safety API and assert archive mode
refuses before creating the run directory. Confirm plan-only remains read-only.

**Step 2: Add failing launcher wiring assertions**

Assert the shell wrapper:

- accepts `--config`, `--bind`, `--plan-only`, and `--archive-only`;
- invokes `archive_fresh_research.py` before any research launcher;
- passes repository root, config, and archive root explicitly;
- never uses `rm`, truncation, or broad move globs;
- uses `exec` with `start_all_strategy_research.sh` only after archiver success;
- forwards config and bind through environment variables;
- does not start services for plan-only or archive-only.

**Step 3: Run focused tests and verify red**

Run:

```bash
python3 scripts/tests/test_archive_fresh_research.py
cargo test --quiet --test start_services_script fresh_all_research
```

Expected: FAIL until safety and wrapper behavior exist.

### Task 6: Implement process guard, CLI and full-stack handoff

**Files:**
- Modify: `scripts/archive_fresh_research.py`
- Create: `scripts/start_fresh_all_research.sh`
- Modify: `tests/start_services_script.rs`
- Modify: `README.md`

**Step 1: Implement checkout-scoped process detection**

Inspect matching `trading_system` PIDs and confirm their executable command or
working directory belongs to this checkout. Refuse archive mode with PID and
command details. Do not stop processes automatically.

**Step 2: Implement the Python CLI**

Support `--root`, `--config`, `--archive-root`, `--run-id`, and `--plan-only`.
Print JSON or concise stable text containing inventory, totals, archive path and
tarball hash. Exit nonzero on any unsafe or incomplete archive.

**Step 3: Implement the Bash owner**

Parse public options, run the archiver, return immediately for plan-only and
archive-only, then execute:

```bash
CONFIG_PATH="$CONFIG_PATH" BIND_ADDR="$BIND_ADDR" \
  exec bash scripts/start_all_strategy_research.sh
```

The existing all-strategy owner remains responsible for every runtime child and
cleanup signal.

**Step 4: Document the operator command**

Add the fresh-run command, archive location, no-truncation guarantee, plan-only
preview, and Ctrl-C shutdown behavior to README.

**Step 5: Verify focused green**

Run Python tests, Bash syntax, and the full launcher test target.

### Task 7: Complete safe verification

**Files:**
- Verify: `scripts/archive_fresh_research.py`
- Verify: `scripts/start_fresh_all_research.sh`
- Verify: `scripts/tests/test_archive_fresh_research.py`
- Verify: `tests/start_services_script.rs`

**Step 1: Compile and syntax-check scripts**

Run:

```bash
PYTHONPYCACHEPREFIX=/tmp/fbcd_fresh_research_pycache \
  python3 -m py_compile scripts/archive_fresh_research.py \
  scripts/tests/test_archive_fresh_research.py
bash -n scripts/start_fresh_all_research.sh
```

Expected: exit 0.

**Step 2: Run the complete temporary-repository archive suite**

Run:

```bash
python3 scripts/tests/test_archive_fresh_research.py
```

Expected: all pass; no real workspace data changes.

**Step 3: Run a real-workspace preview only**

Run:

```bash
bash scripts/start_fresh_all_research.sh --plan-only
```

Expected: prints a concrete inventory and totals, creates no archive directory,
moves no files, and starts no service.

**Step 4: Verify real data did not move**

Capture configured file paths, sizes, mtimes and hashes before and after the
preview. Assert they are identical.

**Step 5: Run repository checks**

Run:

```bash
cargo fmt --check
git diff --check
cargo test --quiet --test start_services_script
cargo test --quiet
```

Expected: all pass with zero failures.

**Step 6: Commit implementation**

Stage only the archiver, wrapper, tests, README and plan correction. Never stage
`logs/`, `artifacts/`, `output/`, or `tmp/`.

```bash
git commit -m "feat: archive and restart all research data"
```
