# Settlement Startup Integrity Implementation Plan

> **For Claude:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task.

**Goal:** Prevent settlement integrity scans from blocking realtime startup while preserving an explicit operator-run integrity check.

**Architecture:** Keep schema version validation and migrations in `SqliteSettlementStore::open`, but run `PRAGMA quick_check` only immediately after schema creation or migration. Operational diagnostics report integrity as deferred, and a dedicated CLI command performs the expensive scan on demand. The shell startup panel uses bounded metadata/count queries only.

**Tech Stack:** Rust, rusqlite, clap, Bash, Python sqlite3, Cargo integration tests.

---

### Task 1: Make integrity checking explicit

**Files:**
- Modify: `tests/settlement_store.rs`
- Modify: `src/settlement/schema.rs`
- Modify: `src/settlement/store.rs`

**Step 1: Write the failing test**

Change the store diagnostic expectation to `deferred` and add an assertion that `store.integrity_check()` returns `ok` for a healthy database.

**Step 2: Run the focused test to verify it fails**

Run: `cargo test --test settlement_store store_enables_wal_and_foreign_keys -- --exact`

Expected: FAIL because diagnostics still run and return `quick_check=ok`, and `integrity_check` does not exist.

**Step 3: Implement the minimal store behavior**

- Run `quick_check` in schema initialization only when `user_version` changes.
- Return `quick_check="deferred"` from bounded operational diagnostics.
- Add `SqliteSettlementStore::integrity_check()` that runs `PRAGMA quick_check`, requires `ok`, and returns the result.

**Step 4: Run the focused store tests**

Run: `cargo test --test settlement_store`

Expected: all settlement store tests pass.

### Task 2: Add the explicit maintenance CLI

**Files:**
- Modify: `src/main/cli.rs`
- Modify: `src/main/dispatch.rs`
- Modify: `src/main/tests.rs`

**Step 1: Write the failing CLI parsing test**

Add a test parsing:

```text
trading_system settlement-check --database logs/test.sqlite3 --json
```

**Step 2: Run the test to verify it fails**

Run: `cargo test --bin trading_system settlement_check_cli_accepts_database_override -- --exact`

Expected: FAIL because the command does not exist.

**Step 3: Implement the command**

Add `SettlementCheck` with the same config/database override convention as `SettlementTrace`. Dispatch it by opening the store, running `integrity_check`, and printing either concise text or JSON containing database and result.

**Step 4: Run the focused CLI tests**

Run: `cargo test --bin trading_system settlement_check`

Expected: the parsing test passes.

### Task 3: Make runtime and shell diagnostics nonblocking

**Files:**
- Modify: `src/app/tests/settlement_kernel.rs`
- Modify: `scripts/start_services.sh`
- Modify: `tests/start_services_script.rs`

**Step 1: Write failing expectations**

- Expect Rust startup summaries to show `quick_check=deferred` and `WAL/DEFERRED`.
- Require the shell script to contain no hot-path `connection.execute("pragma quick_check")`.
- Require the shell panel to expose `settlement-check` and report `quick_check=deferred`.

**Step 2: Run focused tests to verify they fail**

Run: `cargo test startup_summary_exposes_settlement_modes_wal_health_and_trace_hint`

Run: `cargo test --test start_services_script start_services_script_exposes_settlement_control_plane -- --exact`

Expected: FAIL against the old synchronous scan behavior.

**Step 3: Implement bounded startup diagnostics**

Remove the Python startup `PRAGMA quick_check`, set the displayed state to `deferred`, treat deferred as non-degraded, and add the explicit integrity command hint beside the trace hint.

**Step 4: Run focused runtime/script tests**

Run: `cargo test startup_summary_exposes_settlement_modes_wal_health_and_trace_hint`

Run: `cargo test --test start_services_script`

Expected: all focused tests pass and Bash syntax remains valid.

### Task 4: Verify the full repository

**Files:**
- No new files.

**Step 1: Format**

Run: `cargo fmt --check`

Expected: exit 0.

**Step 2: Run the full suite**

Run: `cargo test`

Expected: exit 0 with no failed tests.

**Step 3: Inspect the diff**

Run: `git diff --check`

Expected: no whitespace errors and no changes under `src/liquidity/engine/` from this fix.

### Task 5: Verify the production symptom

**Files:**
- Runtime only; do not mutate the existing settlement database.

**Step 1: Stop the current supervised runtime gracefully**

Resolve the exact project process tree, send TERM to the owning top-level supervisor, and confirm port 8787 is released. Do not kill unrelated processes.

**Step 2: Start the normal all-strategy research command**

Run: `bash scripts/start_all_strategy_research.sh`

Expected: startup reaches `[SETTLEMENT]`, `[STRATEGY]`, and `[MARKET]` without waiting for a full database scan.

**Step 3: Verify terminal data output**

Wait for the first heartbeat.

Expected: a `[保活]` line contains a live BTC price and a `[Poly]` line/status is rendered; liquidity and Poly files continue refreshing.
