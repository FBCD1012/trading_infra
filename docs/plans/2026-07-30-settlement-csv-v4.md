# Settlement CSV v4 Naming Implementation Plan

> **For Claude:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task.

**Goal:** Rename every active CSV owned by the six unified-settlement lanes to `_v4.csv` and start a clean v4 data generation.

**Architecture:** Configuration remains the source of truth for runtime paths. Production defaults, CLI fallbacks, operational scripts, archive tooling, tests, and documentation move together; prior CSV and pending state are compressed rather than copied into the new active paths.

**Tech Stack:** Rust, Bash, Python, SQLite, CSV, Cargo tests, Python unittest.

---

### Task 1: Lock the v4 path contract with failing tests

**Files:**
- Modify: `src/config/tests.rs`
- Modify: `src/main/tests.rs`
- Modify: `tests/start_services_script.rs`
- Modify: `scripts/tests/test_archive_fresh_research.py`

**Step 1:** Change expected active paths from their v1/v3 names to the approved v4 names.

**Step 2:** Run focused tests and confirm they fail against current defaults:

```bash
cargo test config::tests
cargo test --test start_services_script
python3 -m unittest scripts.tests.test_archive_fresh_research
```

Expected: failures naming the old active paths.

### Task 2: Update production path defaults

**Files:**
- Modify: `config.yaml`
- Modify: `src/config/alert.rs`
- Modify: `src/config/polymarket.rs`
- Modify: `src/config/research.rs`
- Modify: `src/main/cli.rs`

**Step 1:** Replace the seven non-v4 active CSV defaults with the approved v4 paths.

**Step 2:** Run config and CLI tests.

Expected: all focused tests pass.

### Task 3: Update operational and archive tooling

**Files:**
- Modify: `scripts/start_services.sh`
- Modify: `scripts/start_research_supervised.sh`
- Modify: `scripts/start_clean_research.sh`
- Modify: `scripts/watch_microstructure_edge.sh`
- Modify: `scripts/test_alpha_strategies.sh`
- Modify: `scripts/sanitize_research_markouts.py`
- Modify: `scripts/archive_fresh_research.py`
- Modify: `scripts/tests/test_archive_fresh_research.py`

**Step 1:** Replace fallback and monitored CSV paths with v4 paths.

**Step 2:** Ensure the archive manifest selects both historical configured files
and current v4 active files without broad globs.

**Step 3:** Run:

```bash
bash -n scripts/start_services.sh scripts/start_research_supervised.sh scripts/start_clean_research.sh scripts/watch_microstructure_edge.sh scripts/test_alpha_strategies.sh
python3 -m unittest scripts.tests.test_archive_fresh_research
```

Expected: syntax and archive tests pass.

### Task 4: Update isolated test fixtures and current documentation

**Files:**
- Modify: `src/app/tests/helpers.rs`
- Modify: `README.md`

**Step 1:** Rename active-path fixtures to v4 while preserving intentionally
legacy schema fixtures used by rotation tests.

**Step 2:** Update current operator commands and file descriptions in README.
Do not rewrite historical design documents.

### Task 5: Archive pre-v4 active data

**Files:**
- Archive under: `artifacts/runtime_resets/settlement_csv_v4_<timestamp>/`

**Step 1:** Confirm no project runtime processes or port 8787 listener remain.

**Step 2:** Move the explicit old active CSV and pending sidecar paths into the
reset directory.

**Step 3:** Create and list a `.tar.gz`; retain the uncompressed directory until
the archive has been verified readable.

### Task 6: Full verification and clean-start proof

**Step 1:** Search current production/config/script/test sources for obsolete
active CSV names.

**Step 2:** Run:

```bash
cargo fmt --check
cargo test
python3 -m unittest scripts.tests.test_archive_fresh_research
```

Expected: zero failures.

**Step 3:** Start the all-strategy research launcher, verify health, a fresh
SQLite database, and v4 sample/markout paths, then stop the verification session
cleanly.

