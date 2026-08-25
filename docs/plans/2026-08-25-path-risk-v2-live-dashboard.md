# Path Risk V2 Live Dashboard Implementation Plan

> **For Claude:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task.

**Goal:** Render Path Risk V2 Future OOS as a compact M2/M3-style live lifecycle instead of repeating release blockers every polling tick.

**Architecture:** A dedicated Python renderer reads the immutable V2 state/report plus the append-only feature tape and maintains a display-only cursor. The existing V2 launcher keeps ownership of OOS updates and logs raw command output, then invokes the renderer for concise terminal events.

**Tech Stack:** Python 3 standard library, Bash 3.2, Rust/script integration tests.

---

### Task 1: Define renderer behavior with failing tests

**Files:**
- Create: `scripts/tests/test_ten_minute_path_risk_v2_dashboard.py`

**Steps:**

1. Add tests for aligned empty-state window/countdown, rejected M2/M3 feature rows, calibrated prediction formatting, settlement coverage, report progress, and cursor deduplication.
2. Run `python3 -m unittest scripts/tests/test_ten_minute_path_risk_v2_dashboard.py`.
3. Confirm failure because `scripts/lib/ten_minute_path_risk_v2_dashboard.py` is missing.

### Task 2: Implement the V2 renderer

**Files:**
- Create: `scripts/lib/ten_minute_path_risk_v2_dashboard.py`

**Steps:**

1. Implement tolerant JSON and CSV reads, ten-minute window alignment, phase status selection, prediction and settlement formatting, report summary identity, and cursor persistence.
2. Run the new Python unit tests and confirm all pass.

### Task 3: Connect the renderer to the V2 launcher

**Files:**
- Modify: `scripts/start_ten_minute_path_risk_v2_future_oos.sh`
- Modify: `tests/start_ten_minute_path_risk_v2_future_oos_script.rs`

**Steps:**

1. Extend the Rust launcher test first to require raw update logging and V2 renderer invocation; verify RED.
2. Change the launcher so successful update output is appended to its runtime log without terminal echo, then render state/report/feature tape through the new dashboard.
3. Preserve initialization errors, update errors, exit codes and signal handling.
4. Run focused Python, Rust and shell syntax tests.
5. Commit with `feat(scripts): render Path Risk V2 live lifecycle`.

### Task 4: Regression verification

**Files:**
- Verify only.

**Steps:**

1. Run `cargo fmt --check` and `cargo check --workspace --all-targets`.
2. Run `cargo test --test start_services_script --test start_ten_minute_path_risk_v2_future_oos_script`.
3. Run `git diff --check` and audit that model/data files are unchanged.

