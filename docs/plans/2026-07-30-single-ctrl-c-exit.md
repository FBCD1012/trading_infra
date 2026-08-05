# Single Ctrl-C Exit Implementation Plan

> **For Claude:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task.

**Goal:** Make the first Ctrl-C terminate the complete research session without a second operator action or a long launcher wait.

**Architecture:** Remove the Python signal/session proxy and let the foreground launcher own `SIGINT`. Replace sequential per-child grace periods with one short shared deadline for all direct children, followed by automatic named escalation and reaping.

**Tech Stack:** Bash 3.2, Rust integration tests, Python standard-library process fixtures only in tests.

---

### Task 1: Lock the one-press contract in tests

**Files:**
- Modify: `tests/start_services_script.rs`
- Modify: `tests/test_process_tree.py`

**Steps:**
1. Require every public launcher to contain no signal-proxy wrapper.
2. Add a real-process test where one direct child exits on `TERM` and another
   ignores it.
3. Send one `SIGINT` to the lifecycle owner.
4. Assert the owner exits with 130 inside one shared deadline and no child
   survives.
5. Run the focused tests and verify they fail against the current code.

### Task 2: Implement direct single-press shutdown

**Files:**
- Modify: `scripts/lib/process_tree.sh`
- Modify: `scripts/start_all_research.sh`
- Modify: `scripts/start_all_strategy_research.sh`
- Modify: `scripts/start_research_supervised.sh`
- Modify: `scripts/start_clean_research.sh`
- Modify: `scripts/start_services.sh`
- Delete: `scripts/lib/signal_proxy.py`
- Delete: `scripts/tests/test_signal_proxy.py`

**Steps:**
1. Add one shared-deadline direct-child reap helper.
2. Keep shutdown idempotent without discarding the original Ctrl-C.
3. Request all direct-child stops before invoking the shared reap.
4. Remove every signal-proxy wrapper and marker.
5. Use a short configurable internal deadline consistently across owners.
6. Run the focused tests and verify green.

### Task 3: Verify the full runtime wiring

**Files:**
- Verify all modified launchers and tests.

**Steps:**
1. Run Bash syntax checks for all public launchers and lifecycle helpers.
2. Run the real-process lifecycle suites with process-table access.
3. Run the Rust launcher test target.
4. Run `cargo fmt --check`, `git diff --check`, and the full Rust test suite.
5. Inspect the final diff and confirm no strategy or research behavior changed.
