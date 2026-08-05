# Engine Generation Archive and Graceful Shutdown Implementation Plan

> **Migration note (2026-07-30):** Tasks 1–2 document the retired Python
> implementation. The active archive implementation and verification commands
> are defined in `2026-07-30-rust-engine-generation-archive.md`. Tasks 3 onward
> are superseded by `2026-07-30-single-ctrl-c-exit.md`; the signal proxy is
> retired.

> **For Claude:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task.

**Goal:** Archive the complete current engine generation and make every public runtime launcher perform one ordered, fully drained shutdown.

**Architecture:** Expand the existing verified move-only archiver from formal research labels to all active engine-generation outputs. Introduce one terminal-signal proxy, direct-child lifecycle helpers, shared Rust shutdown-signal handling, and an explicit liquidity-engine drain path so nested owners stop sequentially instead of reacting concurrently.

**Tech Stack:** Python 3 standard library, Bash 3.2, Rust/Tokio/Axum, SQLite, SHA-256, tar/gzip.

---

### Task 1: Expand the engine-generation archive inventory

**Files:**
- Modify: `scripts/tests/test_archive_fresh_research.py`
- Modify: `scripts/archive_fresh_research.py`

**Step 1: Write a failing inventory test**

Require configured Polymarket tape/latest quote, decision, Alpha shadow,
liquidity readiness, depth tape, wall state, current health, and current
snapshot files. Require managed `.N`/`.N.gz` rotations for CSV and JSONL
writers. Continue excluding resolved discovery metadata, replay inputs,
`.legacy` files, offline inputs, SLO data, and unrelated files.

**Step 2: Run the test and verify red**

Run:

```bash
python3 scripts/tests/test_archive_fresh_research.py
```

Expected: the new complete-generation inventory test fails because active raw
and audit paths are excluded.

**Step 3: Implement the minimal allowlist expansion**

Add the exact config-aware paths and fixed runtime-cache paths. Replace the
CSV-only rotation set with an explicit managed-rotation key set. Do not add
directory globs or broad `logs/*` matching.

**Step 4: Run the archive suite and verify green**

Run the same Python suite. Expected: all tests pass.

### Task 2: Archive and verify the current engine generation

**Files:**
- Runtime output only:
  `artifacts/runtime_resets/fresh_research/<generation>/`

**Step 1: Prove the project is idle**

Inspect checkout-scoped processes and port `8787`. Refuse to archive if any
writer is running.

**Step 2: Preview the final frozen inventory**

Run the archiver with `--plan-only`, record the exact count and byte total, and
confirm no reusable/history-only input is present.

**Step 3: Validate the SQLite source**

Run SQLite `PRAGMA quick_check` and record `ok` before moving the database.

**Step 4: Execute the move-only archive**

Run `scripts/archive_fresh_research.py` with an explicit generation ID.

**Step 5: Independently verify the result**

Reopen the tarball, verify its SHA-256 file, compare manifest file count and
bytes, and confirm every active source in the manifest is absent while its
archived original exists.

### Task 3: Specify single terminal-signal ownership

**Files:**
- Create: `scripts/tests/test_signal_proxy.py`
- Create: `scripts/lib/signal_proxy.py`
- Modify: `scripts/lib/terminal_dashboard.py`

**Step 1: Write a failing real-process test**

Start a proxy harness whose owner shell has a child in the same child session.
Send `SIGINT` to the proxy. Assert only the owner receives the forwarded
terminal signal, cleanup runs once, the owner explicitly stops and reaps its
child, and stderr contains no `Terminated:`.

**Step 2: Verify red**

Run:

```bash
python3 scripts/tests/test_signal_proxy.py
```

Expected: fail because the proxy does not exist.

**Step 3: Implement the standard-library proxy**

Start the command with `start_new_session=True`, forward the first terminal
signal only to the immediate child PID, wait for normal completion, and reserve
process-group termination for a bounded emergency fallback.

**Step 4: Change dashboard forwarding**

Forward dashboard signals to the immediate child owner PID rather than its
whole process group.

**Step 5: Verify green**

Run the proxy tests and existing dashboard-focused tests.

### Task 4: Add direct-child lifecycle primitives

**Files:**
- Modify: `tests/test_process_tree.py`
- Modify: `scripts/lib/process_tree.sh`

**Step 1: Write failing tests**

Require:

- a stop request can be sent without immediately traversing descendants;
- several direct children can drain concurrently;
- zombies count as stopped for polling;
- every direct child is waited and reaped;
- forced escalation reports the named survivor.

**Step 2: Verify red**

Run:

```bash
python3 tests/test_process_tree.py
```

Expected: new lifecycle APIs are missing.

**Step 3: Implement minimal Bash 3.2 helpers**

Add idempotent cleanup entry, request-stop, bounded wait, named escalation, and
direct-child reap helpers. Keep `stop_process_tree` as an emergency fallback
for descendants that outlive their owner.

**Step 4: Verify green**

Run the process-tree suite with process-table access.

### Task 5: Wire one signal owner through public launchers

**Files:**
- Modify: `tests/start_services_script.rs`
- Modify: `scripts/start_all_research.sh`
- Modify: `scripts/start_all_strategy_research.sh`
- Modify: `scripts/start_research_supervised.sh`
- Modify: `scripts/start_clean_research.sh`
- Modify: `scripts/start_services.sh`

**Step 1: Write failing launcher assertions**

Require public launchers to enter the signal proxy only when they are not
already inside it. Require nested owners to stop only direct children and the
service owner to request strategy/liquidity/Poly shutdown concurrently before
waiting.

**Step 2: Verify red**

Run focused `start_services_script` tests. Expected: missing proxy and ordered
shutdown wiring.

**Step 3: Implement launcher wiring**

Install the proxy at the outermost invocation, propagate its child marker, add
single-entry cleanup guards, disable supervisor restarts before draining, and
use the direct-child lifecycle helpers.

**Step 4: Verify green**

Run Bash syntax checks and the focused Rust launcher tests.

### Task 6: Unify Rust shutdown signals

**Files:**
- Create: `src/shutdown.rs`
- Modify: `src/lib.rs`
- Modify: `src/app/runtime.rs`
- Test: `src/shutdown.rs`

**Step 1: Write failing signal-future tests**

Abstract signal-kind selection so unit tests prove both interrupt and terminate
map to the same shutdown reason and no strategy behavior is involved.

**Step 2: Verify red**

Run the focused Rust test. Expected: module/API missing.

**Step 3: Implement shared shutdown waiting**

On Unix, wait for either `SIGINT` or `SIGTERM`; retain a portable Ctrl-C
fallback. Replace the strategy runtime’s direct `tokio::signal::ctrl_c()` call.

**Step 4: Verify green**

Run focused shutdown and app runtime-data tests.

### Task 7: Drain the liquidity runtime explicitly

**Files:**
- Modify: `src/liquidity/engine/mod.rs`
- Modify: `src/liquidity/service/mod.rs`
- Modify: `src/liquidity/service/http.rs`
- Modify: `src/liquidity/runtime.rs`
- Test: colocated liquidity engine/service tests

**Step 1: Write failing drain tests**

Construct an engine with controlled tasks and recorders. Require shutdown to
stop the driver, drain the depth recorder, drain storage maintenance, and join
owned tasks.

**Step 2: Verify red**

Run focused liquidity tests. Expected: no explicit shutdown API.

**Step 3: Implement cooperative engine shutdown**

Add an internal shutdown channel, structured task ownership, a driver shutdown
branch, blocking-recorder drain through `spawn_blocking`, maintenance drain,
and task joins.

**Step 4: Add HTTP graceful shutdown**

Use the shared signal future with Axum graceful shutdown, then await the engine
drain before returning from `liquidity-serve`.

**Step 5: Verify green**

Run focused liquidity tests.

### Task 8: End-to-end shutdown verification

**Files:**
- Modify: `tests/test_process_tree.py` or create
  `scripts/tests/test_runtime_shutdown.py`
- Modify: `README.md`

**Step 1: Add a disposable nested-runtime harness**

Use short-lived stand-ins for strategy, liquidity, supervisor and watchers.
Send one Ctrl-C and assert ordered markers, one cleanup per owner, exit status
130, no surviving descendants, and no anonymous `Terminated: 15`.

**Step 2: Run and verify red, then green**

First prove the harness catches the old wiring. After launcher changes, run it
again and require all assertions to pass.

**Step 3: Document operator behavior**

Document one Ctrl-C, the drain stages, the bounded forced-stop message, and the
complete-generation archive boundary.

### Task 9: Complete verification

**Files:**
- Verify all modified files

**Step 1: Syntax and formatting**

Run:

```bash
python3 -m py_compile scripts/archive_fresh_research.py scripts/lib/signal_proxy.py
bash -n scripts/start_all_research.sh scripts/start_all_strategy_research.sh \
  scripts/start_research_supervised.sh scripts/start_clean_research.sh \
  scripts/start_services.sh scripts/lib/process_tree.sh
cargo fmt --check
git diff --check
```

**Step 2: Focused suites**

Run:

```bash
python3 scripts/tests/test_archive_fresh_research.py
python3 scripts/tests/test_signal_proxy.py
python3 tests/test_process_tree.py
cargo test --quiet --test start_services_script
cargo test --quiet shutdown
cargo test --quiet liquidity
```

**Step 3: Full repository suite**

Run:

```bash
cargo test --quiet
```

**Step 4: Inspect the final diff**

Confirm no strategy rule, Alpha formula, trigger semantics, paper registration,
pricing logic, or execution gate changed.
