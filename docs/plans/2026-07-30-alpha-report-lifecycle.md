# Alpha Report Lifecycle Implementation Plan

> **For Claude:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task.

**Goal:** Keep the latest live Alpha report as JSON and archive it only after it is superseded or the watcher exits.

**Architecture:** `scripts/test_alpha_strategies.sh` owns a single current-report path. A successful new report archives only the prior path; the signal trap archives the remaining current path. The report command remains responsible solely for producing JSON.

**Tech Stack:** Bash 3.2+, existing Rust script tests, gzip.

---

### Task 1: Lock down delayed report archival

**Files:**
- Modify: `tests/start_services_script.rs`
- Test: `tests/start_services_script.rs`

**Step 1: Write the failing test**

Add a script-level behavioral test using a temporary fake `cargo` executable.
It should source and call the watcher report helper twice, then assert:

- the first generated JSON still exists after the first call;
- the first JSON is compressed only after the second succeeds;
- the second JSON remains uncompressed until cleanup.

**Step 2: Run test to verify it fails**

Run: `cargo test --test start_services_script alpha_strategy_test_defers_archiving_until_report_is_superseded`

Expected: FAIL because the current script invokes `gzip` in every report call.

**Step 3: Write minimal implementation**

Move compression out of the report production path. Store the latest successful
JSON filename, compress its predecessor only after the new filename is known,
and add a shutdown cleanup handler for the final file.

**Step 4: Run test to verify it passes**

Run: `cargo test --test start_services_script alpha_strategy_test_defers_archiving_until_report_is_superseded`

Expected: PASS.

### Task 2: Verify lifecycle and regressions

**Files:**
- Modify: `scripts/test_alpha_strategies.sh`
- Test: `tests/start_services_script.rs`

**Step 1: Run script syntax validation**

Run: `bash -n scripts/test_alpha_strategies.sh`

Expected: exit 0.

**Step 2: Run affected script tests**

Run: `cargo test --test start_services_script`

Expected: all tests pass.

**Step 3: Run project verification**

Run: `cargo fmt --check && cargo test`

Expected: exit 0.
